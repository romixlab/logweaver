//! Level boosts: raises of the filter that end by themselves, everywhere or inside the spans of one name.
//!
//! A boost everywhere raises the filter in force for every thread: [`crate::selects`] and every callsite's cached
//! decision follow the filter raised by each such boost. A boost inside spans takes a slot: each callsite that the
//! raise selects and the filter in force does not keeps the slot in its mask, as does each span callsite of the name.
//! A span of the name opened on a thread enters its slots there; a callsite of the mask is recorded on that thread
//! until the span ends. A mark that is off and in no mask stays one load and one branch.

use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Bytes, Millis, Nanos, Rounding, Seq, units};
use logweaver_core::Level;

use crate::callsite::{Callsite, MarkKind};
use crate::clock::now;
use crate::filter::{self, Filter, FilterOrigin};

/// Boosts in force at once, at most.
pub const BOOSTS_MAX: usize = 16;

/// How long a boost lasts at most: a raise meant to stay is a replace of the filter ([`crate::set_filter`]).
pub const BOOST_LASTING_MAX: Millis<u64> = Millis::new(60 * 60 * 1000);

/// Bytes of the name of the spans a boost is in force inside, at most.
const SPAN_NAME_MAX: Bytes<u16> = Bytes::new(256);

/// Starts and ends of boosts kept for drains that have not handed them on yet; an older one is lost to such a drain.
pub const BOOST_CHANGES_MAX: usize = 64;

/// A boost's number in the process, from 1: the number of the change that put it in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BoostId(NonZeroU64);

impl BoostId {
    /// Its number.
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// The id numbered `id`; `None` for 0.
    pub fn new(id: u64) -> Option<Self> {
        NonZeroU64::new(id).map(Self)
    }
}

/// A raise of the filter that ends by itself, as [`boost`] takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boost {
    /// The raise: while the boost is in force, a target's level is the finer of the filter's and this one's.
    pub filter: Filter,
    /// The name of the spans it is in force inside ([`Callsite::name`]): inside each and its children, on the thread
    /// that opened it, the span itself recorded; `None`: on every thread.
    pub span: Option<Box<str>>,
    /// How long it lasts from its start, at most [`BOOST_LASTING_MAX`].
    pub lasting: Millis<u64>,
}

impl Boost {
    /// A raise by `filter` on every thread, for `lasting`.
    pub const fn everywhere(filter: Filter, lasting: Millis<u64>) -> Self {
        Self {
            filter,
            span: None,
            lasting,
        }
    }

    /// A raise by `filter` inside each span named `span` and its children, for `lasting`.
    pub fn in_spans(span: &str, filter: Filter, lasting: Millis<u64>) -> Self {
        Self {
            filter,
            span: Some(span.into()),
            lasting,
        }
    }
}

/// A boost in force.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveBoost {
    /// Its number.
    pub id: BoostId,
    /// The raise.
    pub filter: Filter,
    /// The name of the spans it is in force inside; `None`: on every thread.
    pub span: Option<Box<str>>,
    /// When it was put in force, on the marks' clock.
    pub since: Nanos<u64>,
    /// When it ends, on the marks' clock: the first drain at or after it ends it ([`end_boosts_due`]).
    pub until: Nanos<u64>,
    /// Who put it in force.
    pub origin: FilterOrigin,
}

/// One start or end of a boost, as a drain hands it to its sink ([`crate::Sink::boost`]).
///
/// Changes are numbered in the process from 1, starts and ends counted together: a gap between two changes a sink is
/// handed means changes it lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoostChange {
    /// A boost put in force at its `since`; its number is its id.
    Start(ActiveBoost),
    /// A boost ended: the filter without it is in force again.
    End {
        /// Its number.
        seq: Seq<units::Event, u64>,
        /// When it ended, on the marks' clock.
        at: Nanos<u64>,
        /// The boost.
        boost: BoostId,
        /// Who ended it before its time ([`end_boost`]); `None`: its time ran out.
        ended_by: Option<FilterOrigin>,
    },
}

impl BoostChange {
    /// Its number in the process.
    fn seq(&self) -> Seq<units::Event, u64> {
        match self {
            Self::Start(active) => Seq::new(active.id.get()),
            Self::End { seq, .. } => *seq,
        }
    }
}

/// Why a boost was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoostError {
    /// [`BOOSTS_MAX`] boosts are in force.
    TooMany,
    /// It lasts no time, or longer than [`BOOST_LASTING_MAX`].
    Lasting,
    /// The name of its spans is empty or longer than 256 bytes.
    Span,
}

impl fmt::Display for BoostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooMany => write!(f, "{BOOSTS_MAX} boosts are in force"),
            Self::Lasting => write!(
                f,
                "a boost lasts more than 0 ms and at most {} ms",
                BOOST_LASTING_MAX.get()
            ),
            Self::Span => write!(
                f,
                "a span's name is not empty and at most {} bytes",
                SPAN_NAME_MAX.get()
            ),
        }
    }
}

impl std::error::Error for BoostError {}

/// The boost of each slot that is in force inside spans; 0 for a slot that holds none.
pub(crate) static SLOT_BOOST: [AtomicU64; BOOSTS_MAX] = [const { AtomicU64::new(0) }; BOOSTS_MAX];

/// The earliest end of a boost in force, in ns of the marks' clock; `u64::MAX` while none is.
static NEXT_END: AtomicU64 = AtomicU64::new(u64::MAX);

/// The number of the latest change; 0 before the first.
static CHANGE_SEQ: AtomicU64 = AtomicU64::new(0);

/// The boosts in force, by slot, and the latest changes; kept with the filter, under its lock.
#[derive(Debug)]
pub(crate) struct Boosts {
    slots: [Option<ActiveBoost>; BOOSTS_MAX],
    /// The latest changes, oldest first, at most [`BOOST_CHANGES_MAX`].
    changes: VecDeque<BoostChange>,
}

impl Boosts {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { None }; BOOSTS_MAX],
            changes: VecDeque::new(),
        }
    }

    /// `filter` raised by every boost in force everywhere.
    pub(crate) fn raise(&self, filter: &Filter) -> Filter {
        self.slots
            .iter()
            .flatten()
            .filter(|b| b.span.is_none())
            .fold(filter.clone(), |raised, b| raised.raised(&b.filter))
    }

    /// The finest level a boost inside spans selects for any target; `None` while none is in force.
    pub(crate) fn max_level_in_spans(&self) -> Option<Level> {
        self.slots
            .iter()
            .flatten()
            .filter(|b| b.span.is_some())
            .map(|b| b.filter.max_level())
            .fold(None, Option::max)
    }

    /// The slots of the boosts inside spans that select `callsite` (unless the filter in force does, `on`) and that
    /// `callsite` opens: the masks it keeps.
    pub(crate) fn masks(&self, callsite: &Callsite, on: bool) -> (u16, u16) {
        let (mut inside, mut opens) = (0_u16, 0_u16);
        for (slot, active) in self.slots.iter().enumerate() {
            let Some(active) = active else { continue };
            let Some(name) = &active.span else { continue };
            let bit = 1_u16 << slot;
            if !on && active.filter.selects(callsite.target(), callsite.level()) {
                inside |= bit;
            }
            if callsite.kind() == MarkKind::Span && callsite.name() == &**name {
                opens |= bit;
            }
        }
        (inside, opens)
    }

    /// Puts `active` in force in a free slot; `false` when none is free.
    fn start(&mut self, active: ActiveBoost) -> bool {
        let Some(slot) = self.slots.iter().position(Option::is_none) else {
            return false;
        };
        if let Some(bit) = SLOT_BOOST.get(slot)
            && active.span.is_some()
        {
            bit.store(active.id.get(), Ordering::Relaxed);
        }
        self.keep(BoostChange::Start(active.clone()));
        if let Some(free) = self.slots.get_mut(slot) {
            *free = Some(active);
        }
        self.next_end();
        true
    }

    /// Ends the boosts `ends` picks at `at`, each with who `ends` gives as ending it; `true` when it ended any.
    fn end(&mut self, at: Nanos<u64>, ends: impl Fn(&ActiveBoost) -> Option<Option<FilterOrigin>>) -> bool {
        let mut ended = Vec::new();
        for (slot, held) in self.slots.iter_mut().enumerate() {
            let Some(ended_by) = held.as_ref().and_then(&ends) else {
                continue;
            };
            if let Some(active) = held.take() {
                if let Some(bit) = SLOT_BOOST.get(slot) {
                    bit.store(0, Ordering::Relaxed);
                }
                ended.push((active.id, ended_by));
            }
        }
        for &(boost, ended_by) in &ended {
            let seq = next_seq();
            self.keep(BoostChange::End {
                seq,
                at,
                boost,
                ended_by,
            });
        }
        self.next_end();
        !ended.is_empty()
    }

    /// Keeps `change` for the drains, the oldest let go past [`BOOST_CHANGES_MAX`].
    fn keep(&mut self, change: BoostChange) {
        if self.changes.len() >= BOOST_CHANGES_MAX {
            self.changes.pop_front();
        }
        let seq = change.seq();
        self.changes.push_back(change);
        CHANGE_SEQ.store(seq.get(), Ordering::Release);
    }

    fn next_end(&self) {
        let next = self.slots.iter().flatten().map(|b| b.until.get()).min();
        NEXT_END.store(next.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// Appends to `into` the changes after number `seen`, oldest first, as far as they are kept; with `seen` `None`,
    /// the start of each boost in force: the boosts in force when a drain first looks. Returns the number of the
    /// latest change.
    pub(crate) fn changes_since(&self, seen: Option<u64>, into: &mut Vec<BoostChange>) -> u64 {
        match seen {
            None => {
                let mut starts: Vec<&ActiveBoost> = self.slots.iter().flatten().collect();
                starts.sort_unstable_by_key(|b| b.id);
                into.extend(starts.into_iter().cloned().map(BoostChange::Start));
            }
            Some(seen) => into.extend(self.changes.iter().filter(|c| c.seq().get() > seen).cloned()),
        }
        CHANGE_SEQ.load(Ordering::Relaxed)
    }

    /// The boosts in force, oldest first.
    fn active(&self) -> Vec<ActiveBoost> {
        let mut all: Vec<ActiveBoost> = self.slots.iter().flatten().cloned().collect();
        all.sort_unstable_by_key(|b| b.id);
        all
    }
}

/// The number of the next change.
fn next_seq() -> Seq<units::Event, u64> {
    Seq::new(CHANGE_SEQ.load(Ordering::Relaxed)).next()
}

/// The number of the latest change of a boost; 0 before the first. One load: a drain's check for news.
pub(crate) fn latest_change() -> u64 {
    CHANGE_SEQ.load(Ordering::Acquire)
}

/// Puts `boost` in force from now, as a call in the process ([`FilterOrigin::Call`]).
///
/// # Errors
///
/// When [`BOOSTS_MAX`] boosts are in force, it lasts no time or past [`BOOST_LASTING_MAX`], or the name of its spans
/// is empty or longer than 256 bytes.
pub fn boost(boost: Boost) -> Result<BoostId, BoostError> {
    boost_from(boost, FilterOrigin::Call)
}

/// Puts `boost` in force from now as [`boost`] does, the change recorded as coming from `origin`.
///
/// Every callsite seen so far is decided again, then the [`crate::on_replace`] hooks run. The start is kept for the
/// next drain to hand to its sink. The boost ends at the first drain at or after its end ([`end_boosts_due`]), or at
/// [`end_boost`].
///
/// # Errors
///
/// As [`boost`].
pub fn boost_from(boost: Boost, origin: FilterOrigin) -> Result<BoostId, BoostError> {
    let lasting: Nanos<u64> = boost.lasting.to_saturating(Rounding::Truncate);
    if lasting.get() == 0 || boost.lasting > BOOST_LASTING_MAX {
        return Err(BoostError::Lasting);
    }
    if let Some(name) = &boost.span
        && (name.is_empty() || name.len() > usize::from(SPAN_NAME_MAX.get()))
    {
        return Err(BoostError::Span);
    }
    let since = now();
    filter::reselect(|boosts| {
        let seq = next_seq();
        let id = BoostId::new(seq.get()).ok_or(BoostError::TooMany)?;
        let active = ActiveBoost {
            id,
            filter: boost.filter,
            span: boost.span,
            since,
            until: Nanos::new(since.get().saturating_add(lasting.get())),
            origin,
        };
        if boosts.start(active) {
            Ok(id)
        } else {
            Err(BoostError::TooMany)
        }
    })
}

/// Ends boost `id` before its time, the end recorded as coming from `origin`; `false` when it is not in force.
pub fn end_boost(id: BoostId, origin: FilterOrigin) -> bool {
    let at = now();
    filter::reselect(|boosts| {
        let ended = boosts.end(at, |b| (b.id == id).then_some(Some(origin)));
        if ended { Ok(()) } else { Err(()) }
    })
    .is_ok()
}

/// Ends each boost whose end is at or before `at`, a time of the marks' clock, as of `at`.
///
/// Each [`crate::Drain::drain`] calls it with the time it starts: a boost ends at the first drain at or after its end.
/// Before any end is due it costs one load.
pub fn end_boosts_due(at: Nanos<u64>) {
    if at.get() < NEXT_END.load(Ordering::Relaxed) {
        return;
    }
    // Ok when it ended some: the callsites are decided again.
    let _ended = filter::reselect(|boosts| {
        let ended = boosts.end(at, |b| (b.until <= at).then_some(None));
        if ended { Ok(()) } else { Err(()) }
    });
}

/// Appends to `into` the changes after number `seen` and returns the latest's, as [`Boosts::changes_since`] does.
pub(crate) fn changes_since(seen: Option<u64>, into: &mut Vec<BoostChange>) -> u64 {
    filter::with_boosts(|boosts| boosts.changes_since(seen, into))
}

/// The boosts in force, oldest first.
pub fn boosts() -> Vec<ActiveBoost> {
    filter::with_boosts(Boosts::active)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_boost_that_lasts_no_time_or_too_long_is_refused() {
        let off = Filter::OFF;
        assert_eq!(
            boost(Boost::everywhere(off.clone(), Millis::new(0))),
            Err(BoostError::Lasting)
        );
        let past = Millis::new(BOOST_LASTING_MAX.get().saturating_add(1));
        assert_eq!(boost(Boost::everywhere(off.clone(), past)), Err(BoostError::Lasting));
        assert_eq!(
            boost(Boost::in_spans("", off.clone(), Millis::new(1))),
            Err(BoostError::Span)
        );
        let long = "s".repeat(usize::from(SPAN_NAME_MAX.get()) + 1);
        assert_eq!(
            boost(Boost::in_spans(&long, off, Millis::new(1))),
            Err(BoostError::Span)
        );
        assert!(boosts().is_empty(), "none put in force");
    }

    #[test]
    fn past_the_max_a_boost_is_refused_until_one_ends() {
        let lasting = Millis::new(60_000);
        let ids: Vec<BoostId> = (0..BOOSTS_MAX)
            .map(|_| boost(Boost::everywhere(Filter::OFF, lasting)).unwrap())
            .collect();
        assert_eq!(boost(Boost::everywhere(Filter::OFF, lasting)), Err(BoostError::TooMany));
        let last = ids.last().copied().unwrap();
        assert!(end_boost(last, FilterOrigin::Call), "in force");
        assert!(!end_boost(last, FilterOrigin::Call), "ended already");
        assert!(boost(Boost::everywhere(Filter::OFF, lasting)).is_ok(), "a slot is free");
    }
}
