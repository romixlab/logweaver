//! The filter in force and the boosts on it: which callsites are on, decided at a callsite's first mark and again at
//! each change.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use exact_units::{Nanos, Seq};
use logweaver_core::Level;

use crate::boost::{self, ActiveBoost, Boost, BoostChange, BoostError, BoostId, Boosts};
use crate::callsite::{CALLSITES_MAX, Callsite, Interest};
use crate::clock::now;
use crate::filter::{Filter, FilterChange, FilterOrigin};
use crate::sync::lock;

/// Hooks [`on_replace`] keeps at most.
pub const HOOKS_MAX: usize = 8;

/// Changes of the filter kept for drains that have not handed them on yet; an older one is lost to such a drain.
pub const FILTER_CHANGES_MAX: usize = 64;

/// The filter set, the boosts on it, every callsite whose interest they decided, and the latest changes.
struct Selection {
    /// The filter [`set_filter`] put in force.
    filter: Filter,
    /// `filter` raised by every boost in force everywhere: what decides a callsite outside boosted spans.
    in_force: Filter,
    boosts: Boosts,
    seen: Vec<&'static Callsite>,
    /// The latest changes, oldest first, at most [`FILTER_CHANGES_MAX`].
    changes: VecDeque<FilterChange>,
}

impl Selection {
    /// Raises the filter by the boosts again and decides every callsite seen so far again.
    fn reselect(&mut self) {
        self.in_force = self.boosts.raise(&self.filter);
        for callsite in &self.seen {
            decide(&self.in_force, &self.boosts, callsite);
        }
        let max = self.in_force.max_level();
        MAX_RANK.store(max.map_or(0, Level::rank), Ordering::Relaxed);
        let boosted = max.max(self.boosts.max_level_in_spans());
        MAX_RANK_BOOSTED.store(boosted.map_or(0, Level::rank), Ordering::Relaxed);
    }
}

// spirit-level: allow(static-interior-mutability) the one filter of the process: replaced by set_filter, raised by boosts, read by a callsite's first mark
static SELECTION: Mutex<Selection> = Mutex::new(Selection {
    filter: Filter::OFF,
    in_force: Filter::OFF,
    boosts: Boosts::new(),
    seen: Vec::new(),
    changes: VecDeque::new(),
});

/// The rank of the finest level the filter selects anywhere; 0 for none.
static MAX_RANK: AtomicU8 = AtomicU8::new(0);

/// The rank of the finest level the filter or a boost inside spans selects anywhere; 0 for none.
static MAX_RANK_BOOSTED: AtomicU8 = AtomicU8::new(0);

/// The number of the latest change; 0 before the first.
static CHANGE_SEQ: AtomicU64 = AtomicU64::new(0);

// spirit-level: allow(static-interior-mutability) the hooks bridges add once, called after each replace
static HOOKS: Mutex<Vec<fn()>> = Mutex::new(Vec::new());

/// Puts `filter` in force: every callsite seen so far turns on or off at once, then the [`on_replace`] hooks run.
///
/// Boosts in force ([`crate::boost`]) stay in force over it, each until its end.
///
/// The change is kept, with its time on the marks' clock, for the next drain to hand to its sink: a writer records
/// it in the run. Reading that time fixes the marks' [`epoch`](crate::epoch) if no mark or read of the clock fixed
/// it before. A thread that marks while the filter is replaced may record a mark or two by the old filter; a mark
/// that starts after `set_filter` returns, on a thread that has synchronized with the caller, follows the new one.
pub fn set_filter(filter: Filter) {
    set_filter_from(filter, FilterOrigin::Call);
}

/// Puts `filter` in force as [`set_filter`] does, the change recorded as coming from `origin`.
pub fn set_filter_from(filter: Filter, origin: FilterOrigin) {
    {
        let mut selection = lock(&SELECTION);
        let seq = Seq::new(CHANGE_SEQ.load(Ordering::Relaxed)).next();
        if selection.changes.len() >= FILTER_CHANGES_MAX {
            selection.changes.pop_front();
        }
        selection.changes.push_back(FilterChange {
            seq,
            at: now(),
            filter: filter.clone(),
            origin,
        });
        selection.filter = filter;
        selection.reselect();
        CHANGE_SEQ.store(seq.get(), Ordering::Release);
    }
    run_hooks();
}

/// Runs `change` on the boosts; when it returns `Ok`, decides every callsite seen so far again and runs the
/// [`on_replace`] hooks.
fn reselect<R, E>(change: impl FnOnce(&mut Boosts) -> Result<R, E>) -> Result<R, E> {
    let changed = {
        let mut selection = lock(&SELECTION);
        let changed = change(&mut selection.boosts);
        if changed.is_ok() {
            selection.reselect();
        }
        changed
    };
    if changed.is_ok() {
        run_hooks();
    }
    changed
}

/// What `read` reads of the boosts.
fn with_boosts<R>(read: impl FnOnce(&Boosts) -> R) -> R {
    read(&lock(&SELECTION).boosts)
}

/// Runs the [`on_replace`] hooks, copied out and run without a lock: a hook calls back into the filter, as
/// `tracing`'s cache rebuild does.
fn run_hooks() {
    let hooks = lock(&HOOKS).clone();
    for hook in hooks {
        hook();
    }
}

/// The number of the latest change of the filter; 0 before the first. One relaxed load: a drain's check for news.
pub(crate) fn latest_filter_change() -> u64 {
    CHANGE_SEQ.load(Ordering::Acquire)
}

/// Appends to `into` the changes after number `seen`, oldest first, as far as they are kept; with `seen` `None`, the
/// latest change only: the filter in force when a drain first looks.
pub(crate) fn filter_changes_since(seen: Option<u64>, into: &mut Vec<FilterChange>) {
    let selection = lock(&SELECTION);
    match seen {
        None => into.extend(selection.changes.back().cloned()),
        Some(seen) => into.extend(
            selection
                .changes
                .iter()
                .filter(|change| change.seq.get() > seen)
                .cloned(),
        ),
    }
}

/// The filter in force, as [`set_filter`] put it: without the boosts on it.
pub fn filter() -> Filter {
    lock(&SELECTION).filter.clone()
}

/// The finest level the filter in force, raised by the boosts everywhere, selects for any target; `None` when it
/// selects nothing.
pub fn max_level() -> Option<Level> {
    Level::from_rank(MAX_RANK.load(Ordering::Relaxed))
}

/// The finest level a mark may be recorded at anywhere: [`max_level`], raised also by the boosts inside spans; `None`
/// when nothing is selected.
///
/// A bridge whose API checks one global level before it calls the bridge, as `log` does, sets that level from it, so
/// that a boost inside spans reaches the calls made within those spans.
pub fn max_level_boosted() -> Option<Level> {
    Level::from_rank(MAX_RANK_BOOSTED.load(Ordering::Relaxed))
}

/// Whether the filter in force, raised by the boosts everywhere, selects marks of `target` at `level`.
///
/// It takes the filter's lock: for a cache's first look at a callsite, as `tracing`'s `register_callsite`, never
/// for each mark.
pub fn selects(target: &str, level: Level) -> bool {
    lock(&SELECTION).in_force.selects(target, level)
}

/// Adds `hook`, called after each [`set_filter`] and each start and end of a boost: for a bridge that keeps a cache of its own, as `tracing` does.
///
/// # Panics
///
/// When [`HOOKS_MAX`] hooks are added already.
pub fn on_replace(hook: fn()) {
    let mut hooks = lock(&HOOKS);
    assert!(hooks.len() < HOOKS_MAX, "at most HOOKS_MAX hooks are added");
    hooks.push(hook);
}

/// Decides and keeps the interest of `callsite` under the filter `in_force` and the boosts inside spans.
fn decide(in_force: &Filter, boosts: &Boosts, callsite: &Callsite) -> Interest {
    let on = in_force.selects(callsite.target(), callsite.level());
    let (inside, opens) = boosts.masks(callsite, on);
    callsite.set_boosts(inside, opens);
    let interest = if on {
        Interest::On
    } else if inside != 0 || opens != 0 {
        Interest::Boosted
    } else {
        Interest::Off
    };
    callsite.set_interest(interest);
    interest
}

/// Decides the interest of a callsite not seen before, and keeps it so that [`set_filter`] decides it again;
/// [`Interest::Lost`] once [`CALLSITES_MAX`] are seen.
#[cold]
fn see(callsite: &'static Callsite) -> Interest {
    let mut selection = lock(&SELECTION);
    if let Some(known) = callsite.interest_seen() {
        return known;
    }
    if selection.seen.len() >= CALLSITES_MAX {
        callsite.set_interest(Interest::Lost);
        return Interest::Lost;
    }
    selection.seen.push(callsite);
    decide(&selection.in_force, &selection.boosts, callsite)
}

impl Callsite {
    /// Whether the filter in force selects it, decided at the first call and again at each [`set_filter`].
    #[inline]
    pub fn is_on(&'static self) -> bool {
        self.interest() == Interest::On
    }

    /// Its interest, decided at the first call.
    #[inline]
    pub(crate) fn interest(&'static self) -> Interest {
        self.interest_seen().unwrap_or_else(|| see(self))
    }
}

/// Puts `boost` in force from now, as a call in the process ([`FilterOrigin::Call`]).
///
/// # Errors
///
/// When [`crate::BOOSTS_MAX`] boosts are in force, it lasts no time or past [`crate::BOOST_LASTING_MAX`], or the name of its spans
/// is empty or longer than 256 bytes.
pub fn boost(boost: Boost) -> Result<BoostId, BoostError> {
    boost_from(boost, FilterOrigin::Call)
}

/// Puts `boost` in force from now as [`boost`] does, the change recorded as coming from `origin`.
///
/// Every callsite seen so far is decided again, then the [`on_replace`] hooks run. The start is kept for the
/// next drain to hand to its sink. The boost ends at the first drain at or after its end ([`end_boosts_due`]), or at
/// [`end_boost`].
///
/// # Errors
///
/// As [`boost`].
pub fn boost_from(boost: Boost, origin: FilterOrigin) -> Result<BoostId, BoostError> {
    let lasting = boost.check()?;
    let since = now();
    reselect(|boosts| boosts.begin(boost, origin, since, lasting))
}

/// Ends boost `id` before its time, the end recorded as coming from `origin`; `false` when it is not in force.
pub fn end_boost(id: BoostId, origin: FilterOrigin) -> bool {
    let at = now();
    reselect(|boosts| {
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
    if !boost::any_due(at) {
        return;
    }
    // Ok when it ended some: the callsites are decided again.
    let _ended = reselect(|boosts| {
        let ended = boosts.end(at, |b| (b.until <= at).then_some(None));
        if ended { Ok(()) } else { Err(()) }
    });
}

/// Appends to `into` the changes of the boosts after number `seen` and returns the latest's, as
/// [`Boosts::changes_since`] does.
pub(crate) fn boost_changes_since(seen: Option<u64>, into: &mut Vec<BoostChange>) -> u64 {
    with_boosts(|boosts| boosts.changes_since(seen, into))
}

/// The boosts in force, oldest first.
pub fn boosts() -> Vec<ActiveBoost> {
    with_boosts(Boosts::active)
}

#[cfg(test)]
mod tests {
    use exact_units::Millis;

    use super::*;
    use crate::boost::{BOOST_LASTING_MAX, BOOSTS_MAX, SPAN_NAME_MAX};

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
