//! Byte budgets per target: past its budget in an interval, a target's records are dropped and counted.
//!
//! Each target gets a slot at the first recorded mark of one of its callsites. A slot holds the bytes its target's
//! records took in the current interval, for every thread. A thread takes the bytes in grants and spends a grant
//! under its own buffer's lock, so a record under budget costs a comparison and a subtraction.

use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Bytes, Count, Millis, Nanos, units};

/// Bytes each target's records take at most in a [`BUDGET_INTERVAL`] unless [`set_target_budget`] says otherwise:
/// about 500 000 spans with a few numbers each.
pub const TARGET_BUDGET_DEFAULT: Bytes<u32> = Bytes::new(16 << 20);

/// The interval a target's budget is for: its records start afresh at each whole interval of the marks' clock.
pub const BUDGET_INTERVAL: Millis<u64> = Millis::new(1000);

/// Targets with a budget of their own at most; the callsites of further targets share one, named [`OTHER_TARGETS`].
pub const TARGETS_MAX: usize = 4096;

/// The target that the targets past [`TARGETS_MAX`] share, as [`OverBudget::target`] names it.
pub const OTHER_TARGETS: &str = "*";

/// Bytes a thread takes from its target's budget at once, at most: what a thread took but did not spend by the end
/// of an interval is lost to the others.
const GRANT_MAX: u32 = 4096;

/// A budget's share a thread takes at once, below [`GRANT_MAX`].
const GRANT_SHARE: u32 = 16;

/// [`BUDGET_INTERVAL`] in ns, not 0.
const INTERVAL: NonZeroU64 =
    NonZeroU64::new(BUDGET_INTERVAL.get().saturating_mul(1_000_000)).expect("an interval is not empty");

/// [`target_budget`] while none is set.
const NO_BUDGET: u64 = u64::MAX;

#[expect(clippy::as_conversions, reason = "a u32 widens to u64, and `u64::from` is not const")]
static BUDGET: AtomicU64 = AtomicU64::new(TARGET_BUDGET_DEFAULT.get() as u64);

/// Per slot: the interval's number in the high 32 bits, the bytes its records took in it in the low 32.
static USED: [AtomicU64; TARGETS_MAX] = [const { AtomicU64::new(0) }; TARGETS_MAX];

/// Sets the bytes each target's records may take in a [`BUDGET_INTERVAL`]; `None` takes no budget.
///
/// A thread follows the new budget from its next interval of each target.
pub fn set_target_budget(budget: Option<Bytes<u32>>) {
    BUDGET.store(budget.map_or(NO_BUDGET, |b| u64::from(b.get())), Ordering::Relaxed);
}

/// The bytes each target's records may take in a [`BUDGET_INTERVAL`]: [`TARGET_BUDGET_DEFAULT`] unless set; `None`
/// while none is set.
pub fn target_budget() -> Option<Bytes<u32>> {
    u32::try_from(BUDGET.load(Ordering::Relaxed)).ok().map(Bytes::new)
}

/// What a target's records lost past its budget since the drain before, as a drain hands it to its sink
/// ([`crate::Sink::over_budget`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverBudget {
    /// The target, as its callsites name it ([`crate::Callsite::target`]); [`OTHER_TARGETS`] for those past
    /// [`TARGETS_MAX`].
    pub target: &'static str,
    /// Records dropped.
    pub dropped: Count<units::Record, u64>,
    /// Bytes of the records dropped, as the thread's buffer would have held them.
    pub bytes: Bytes<u64>,
}

/// The targets seen so far, each with its slot; kept with the callsites, under their lock.
#[derive(Debug)]
pub(crate) struct Targets {
    names: Vec<&'static str>,
    slots: BTreeMap<&'static str, u16>,
}

impl Targets {
    pub(crate) const fn new() -> Self {
        Self {
            names: Vec::new(),
            slots: BTreeMap::new(),
        }
    }

    /// The slot of `target`, given at its first call; past [`TARGETS_MAX`], the last slot, of [`OTHER_TARGETS`].
    pub(crate) fn slot(&mut self, target: &'static str) -> u16 {
        if let Some(&slot) = self.slots.get(target) {
            return slot;
        }
        let Ok(slot) = u16::try_from(self.names.len()) else {
            return other_slot();
        };
        if usize::from(slot) >= TARGETS_MAX.saturating_sub(1) {
            return other_slot();
        }
        self.names.push(target);
        self.slots.insert(target, slot);
        slot
    }

    /// The target of `slot`.
    pub(crate) fn name(&self, slot: usize) -> &'static str {
        self.names.get(slot).copied().unwrap_or(OTHER_TARGETS)
    }
}

/// The slot the targets past [`TARGETS_MAX`] share.
const fn other_slot() -> u16 {
    const { assert!(TARGETS_MAX <= 1 << 16, "a slot fits a u16") };
    #[expect(
        clippy::as_conversions,
        clippy::cast_possible_truncation,
        reason = "the assert above proves it fits, and `u16::try_from` is not const"
    )]
    let last = (TARGETS_MAX - 1) as u16;
    last
}

/// One thread's grant of one target's budget, and what that target's records lost on the thread since the drain
/// before.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Credit {
    /// The end of the interval the grant is of, in ns of the marks' clock.
    until: Nanos<u64>,
    /// Bytes of the grant left.
    left: u32,
    /// The budget is spent until `until`: records are dropped without asking for a grant.
    spent: bool,
    /// Records dropped since the drain before.
    pub(crate) dropped: Count<units::Record, u64>,
    /// Their bytes.
    pub(crate) dropped_size: Bytes<u64>,
}

/// One thread's grants, by slot.
#[derive(Debug, Default)]
pub(crate) struct Credits {
    by_slot: Vec<Credit>,
    /// Some credit counts a drop since the drain before.
    pub(crate) dropped: bool,
}

impl Credits {
    /// Spends `len` bytes of the budget of target `slot` on a record that ends at `at`; `false` when the budget is
    /// spent: the record is dropped and counted.
    #[inline]
    pub(crate) fn spend(&mut self, slot: u16, len: usize, at: Nanos<u64>) -> bool {
        let len = u32::try_from(len).unwrap_or(u32::MAX);
        if let Some(credit) = self.by_slot.get_mut(usize::from(slot))
            && at < credit.until
            && credit.left >= len
        {
            credit.left = credit.left.saturating_sub(len);
            return true;
        }
        self.grant(slot, len, at)
    }

    /// Spends from a new grant, or counts the record dropped.
    #[cold]
    #[inline(never)]
    fn grant(&mut self, slot: u16, len: u32, at: Nanos<u64>) -> bool {
        let index = usize::from(slot);
        if self.by_slot.len() <= index {
            self.by_slot.resize(index.saturating_add(1), Credit::default());
        }
        let Some(credit) = self.by_slot.get_mut(index) else {
            return true;
        };
        if at >= credit.until {
            let nth = nth(at);
            credit.until = Nanos::new(nth.saturating_add(1).saturating_mul(INTERVAL.get()));
            credit.left = 0;
            credit.spent = false;
        }
        if !credit.spent {
            match take(index, len, nth(at)) {
                Some(granted) => {
                    credit.left = granted.saturating_sub(len);
                    return true;
                }
                None => credit.spent = true,
            }
        }
        credit.dropped = Count::new(credit.dropped.get().saturating_add(1));
        credit.dropped_size = Bytes::new(credit.dropped_size.get().saturating_add(u64::from(len)));
        self.dropped = true;
        false
    }

    /// Hands each target's drops since the last call to `out`, by slot, and starts counting afresh.
    pub(crate) fn take_dropped(&mut self, out: &mut impl FnMut(usize, u64, u64)) {
        if !self.dropped {
            return;
        }
        self.dropped = false;
        for (slot, credit) in self.by_slot.iter_mut().enumerate() {
            if credit.dropped.get() != 0 {
                out(slot, credit.dropped.get(), credit.dropped_size.get());
                credit.dropped = Count::new(0);
                credit.dropped_size = Bytes::new(0);
            }
        }
    }
}

/// The number of the interval that `at` falls in, from 0 at the marks' epoch.
fn nth(at: Nanos<u64>) -> u64 {
    // spirit-level: allow(exact-units-in-bodies) whole intervals in a time: a count, which has no unit to keep
    at.get() / INTERVAL
}

/// A grant of at least `len` bytes of slot `slot`'s budget in the interval numbered `nth`; `None` when fewer are left.
/// Without a budget, a grant that lasts the interval.
fn take(slot: usize, len: u32, nth: u64) -> Option<u32> {
    let Ok(budget) = u32::try_from(BUDGET.load(Ordering::Relaxed)) else {
        return Some(u32::MAX);
    };
    let used = USED.get(slot)?;
    // The interval's number wraps after 2^32 of them: 136 years of 1 s.
    let nth = nth & u64::from(u32::MAX);
    let want = len.max((budget / GRANT_SHARE).min(GRANT_MAX));
    let mut seen = used.load(Ordering::Relaxed);
    loop {
        let spent = if seen >> 32 == nth {
            seen & u64::from(u32::MAX)
        } else {
            0
        };
        let left = u64::from(budget).saturating_sub(spent);
        if left < u64::from(len) {
            return None;
        }
        let granted = u64::from(want).min(left);
        let next = nth << 32 | spent.saturating_add(granted);
        match used.compare_exchange_weak(seen, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return u32::try_from(granted).ok(),
            Err(now) => seen = now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_past_the_max_share_the_last_slot() {
        let mut targets = Targets::new();
        let names: Vec<&'static str> = (0..=TARGETS_MAX)
            .map(|i| &*Box::leak(format!("t{i}").into_boxed_str()))
            .collect();
        for (i, name) in names.iter().enumerate() {
            let slot = targets.slot(name);
            if i < TARGETS_MAX - 1 {
                assert_eq!(usize::from(slot), i, "{name} has a slot of its own");
            } else {
                assert_eq!(slot, other_slot(), "{name} shares the last");
            }
        }
        assert_eq!(targets.slot("t3"), 3, "a target keeps its slot");
        assert_eq!(targets.name(3), "t3");
        assert_eq!(targets.name(usize::from(other_slot())), OTHER_TARGETS);
    }

    #[test]
    fn a_spent_budget_drops_until_the_next_interval() {
        set_target_budget(Some(Bytes::new(1000)));
        let mut credits = Credits::default();
        let kept = (0..15).filter(|_| credits.spend(2, 100, Nanos::new(5))).count();
        assert_eq!(kept, 10, "1000 bytes of 100-byte records");
        let mut dropped = Vec::new();
        credits.take_dropped(&mut |slot, records, bytes| dropped.push((slot, records, bytes)));
        assert_eq!(dropped, [(2, 5, 500)], "the drops, by slot");
        assert!(
            credits.spend(3, 100, Nanos::new(5)),
            "another target has a budget of its own"
        );
        assert!(
            credits.spend(2, 100, Nanos::new(INTERVAL.get())),
            "the next interval starts afresh"
        );
        set_target_budget(None);
        assert!(
            (0..100).all(|_| credits.spend(4, 100, Nanos::new(INTERVAL.get()))),
            "no budget, nothing dropped"
        );
        assert_eq!(target_budget(), None);
    }
}
