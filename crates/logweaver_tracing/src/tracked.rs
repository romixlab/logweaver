//! The spans a layer records, by the Registry's ids: the id of each one's state in the recorder.
//!
//! A span's extensions would hold the same, but each read takes a lookup of the span in the Registry and a lock, and
//! each insert boxes the value. This table takes neither. It holds [`TABLE_LEN`] entries, open addressed: a span's
//! entry is one of the [`PROBES_MAX`] from the place its id hashes to. Any thread reads an entry without a lock. The
//! thread that makes a span writes its entry, and the one that closes it clears it. A span whose entries are all
//! taken goes into a locked map aside, of [`crate::SPANS_OPEN_MAX`] spans at most.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::SPANS_OPEN_MAX;
use crate::callsites::{Spread, lock};

/// Entries of the table: spans it holds at once before they go aside.
pub(crate) const TABLE_LEN: usize = 1 << 14;

/// The shift that leaves the top bits of a product, as many as name a place in the table.
const PLACE_SHIFT: u32 = u64::BITS - TABLE_LEN.trailing_zeros();
const _: () = assert!(TABLE_LEN.is_power_of_two(), "a place is the top bits of a product");

/// Entries a span's entry may be among, from the place its id hashes to.
pub(crate) const PROBES_MAX: usize = 16;

/// An odd constant near 2^64 over the golden ratio: its product spreads an id over the high bits.
const SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;

/// The bits of a Registry's span id that name its slot: sharded-slab's default layout puts the slot's address and
/// thread in the low 51 bits and a generation above, new at each reuse of the slot.
///
/// The place of a span hashes these bits alone. A thread whose spans reuse one slot then takes one entry, whose
/// cache line stays on its core; with the generation, each span would take a line another core may hold. Another
/// layout costs only that: any hash finds every span.
const SLOT_MASK: u64 = (1 << 51) - 1;

/// One span's entry: free while its state is 0.
///
/// A span takes it by setting the state first, then its id; it is freed in the other order. A reader that finds its
/// id reads a state set for that id.
struct Entry {
    id: AtomicU64,
    state: AtomicU64,
}

/// The spans a layer records, by the Registry's ids.
pub(crate) struct Tracked {
    entries: Box<[Entry]>,
    aside: Mutex<HashMap<u64, NonZeroU64, Spread>>,
    /// Spans in `aside`, so that a lookup that misses the table takes its lock only when it holds any.
    aside_len: AtomicUsize,
}

/// The place in the table that `id` hashes to.
#[inline]
#[expect(
    clippy::as_conversions,
    reason = "the product shifted by PLACE_SHIFT is below TABLE_LEN, a usize"
)]
fn place(id: u64) -> usize {
    ((id & SLOT_MASK).wrapping_mul(SPREAD) >> PLACE_SHIFT) as usize
}

impl Tracked {
    pub(crate) fn new() -> Self {
        Self {
            entries: (0..TABLE_LEN)
                .map(|_| Entry {
                    id: AtomicU64::new(0),
                    state: AtomicU64::new(0),
                })
                .collect(),
            aside: Mutex::new(HashMap::with_hasher(Spread::default())),
            aside_len: AtomicUsize::new(0),
        }
    }

    /// The entries span `id` may take, from the place it hashes to, around the table.
    #[inline]
    fn probes(&self, id: u64) -> impl Iterator<Item = &Entry> {
        let (wrapped, from) = self.entries.split_at(place(id).min(self.entries.len()));
        from.iter().chain(wrapped).take(PROBES_MAX)
    }

    /// The entry span `id` hashes to: where it is found unless its place was taken when it was made.
    #[inline]
    fn home(&self, id: u64) -> Option<&Entry> {
        self.entries.get(place(id))
    }

    /// Keeps `state` as the state of span `id`, new to the table; `false` when it holds [`SPANS_OPEN_MAX`] aside.
    #[inline]
    pub(crate) fn insert(&self, id: u64, state: NonZeroU64) -> bool {
        match self.home(id) {
            Some(entry) if Self::take(entry, id, state) => true,
            _ => self.insert_probed(id, state),
        }
    }

    /// Takes `entry` for span `id` when it is free.
    #[inline]
    fn take(entry: &Entry, id: u64, state: NonZeroU64) -> bool {
        let taken = entry
            .state
            .compare_exchange(0, state.get(), Ordering::Acquire, Ordering::Relaxed)
            .is_ok();
        if taken {
            entry.id.store(id, Ordering::Release);
        }
        taken
    }

    /// Keeps span `id` in a later entry of its probes, or aside, when its home entry is taken.
    #[inline(never)]
    fn insert_probed(&self, id: u64, state: NonZeroU64) -> bool {
        self.probes(id).any(|entry| Self::take(entry, id, state)) || self.insert_aside(id, state)
    }

    #[cold]
    fn insert_aside(&self, id: u64, state: NonZeroU64) -> bool {
        let mut aside = lock(&self.aside);
        if aside.len() >= SPANS_OPEN_MAX {
            return false;
        }
        aside.insert(id, state);
        self.aside_len.store(aside.len(), Ordering::Relaxed);
        true
    }

    /// The state of span `id`; `None` when the layer does not record it.
    #[inline]
    pub(crate) fn get(&self, id: u64) -> Option<NonZeroU64> {
        match self.home(id) {
            Some(entry) if entry.id.load(Ordering::Acquire) == id => {
                NonZeroU64::new(entry.state.load(Ordering::Relaxed))
            }
            _ => self.get_probed(id),
        }
    }

    /// The state of span `id` when its home entry holds another span.
    #[inline(never)]
    fn get_probed(&self, id: u64) -> Option<NonZeroU64> {
        match self.probes(id).find(|entry| entry.id.load(Ordering::Acquire) == id) {
            Some(entry) => NonZeroU64::new(entry.state.load(Ordering::Relaxed)),
            None => self.get_aside(id),
        }
    }

    #[inline]
    fn get_aside(&self, id: u64) -> Option<NonZeroU64> {
        if self.aside_len.load(Ordering::Relaxed) == 0 {
            return None;
        }
        lock(&self.aside).get(&id).copied()
    }

    /// Takes span `id` out of the table, at its close; its state, `None` when the layer does not record it.
    #[inline]
    pub(crate) fn remove(&self, id: u64) -> Option<NonZeroU64> {
        match self.home(id) {
            Some(entry) if entry.id.load(Ordering::Acquire) == id => Self::free(entry),
            _ => self.remove_probed(id),
        }
    }

    /// Frees `entry`; the state it held.
    #[inline]
    fn free(entry: &Entry) -> Option<NonZeroU64> {
        let state = NonZeroU64::new(entry.state.load(Ordering::Relaxed));
        entry.id.store(0, Ordering::Relaxed);
        entry.state.store(0, Ordering::Release);
        state
    }

    /// Takes span `id` out of a later entry of its probes, or aside, when its home entry holds another span.
    #[inline(never)]
    fn remove_probed(&self, id: u64) -> Option<NonZeroU64> {
        match self.probes(id).find(|entry| entry.id.load(Ordering::Acquire) == id) {
            Some(entry) => Self::free(entry),
            None => self.remove_aside(id),
        }
    }

    #[cold]
    fn remove_aside(&self, id: u64) -> Option<NonZeroU64> {
        if self.aside_len.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let mut aside = lock(&self.aside);
        let state = aside.remove(&id);
        self.aside_len.store(aside.len(), Ordering::Relaxed);
        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(n: u64) -> NonZeroU64 {
        NonZeroU64::new(n).unwrap()
    }

    #[test]
    fn a_span_is_found_until_it_is_removed() {
        let tracked = Tracked::new();
        assert!(tracked.insert(7, state(3)));
        assert_eq!(tracked.get(7), Some(state(3)));
        assert_eq!(tracked.get(8), None, "a span not inserted");
        assert_eq!(tracked.remove(7), Some(state(3)));
        assert_eq!(tracked.get(7), None, "a removed span");
        assert_eq!(tracked.remove(7), None, "removed once");
    }

    /// Ids that all hash to the place of id 1.
    fn colliding(n: usize) -> Vec<u64> {
        (1..).filter(|id| place(*id) == place(1)).take(n).collect()
    }

    #[test]
    fn spans_past_the_probes_of_a_place_go_aside() {
        let tracked = Tracked::new();
        let ids = colliding(PROBES_MAX + 3);
        for (n, id) in (1..).zip(&ids) {
            assert!(tracked.insert(*id, state(n)));
        }
        assert_eq!(tracked.aside_len.load(Ordering::Relaxed), 3, "three past the probes");
        for (n, id) in (1..).zip(&ids) {
            assert_eq!(tracked.get(*id), Some(state(n)), "found in the table or aside");
        }
        for (n, id) in (1..).zip(&ids) {
            assert_eq!(tracked.remove(*id), Some(state(n)));
        }
        assert_eq!(tracked.aside_len.load(Ordering::Relaxed), 0, "aside is empty again");
        assert!(ids.iter().all(|id| tracked.get(*id).is_none()));
    }

    #[test]
    fn an_entry_freed_is_taken_again() {
        let tracked = Tracked::new();
        let ids = colliding(PROBES_MAX + 1);
        let (last, first) = ids.split_last().unwrap();
        for (n, id) in (1..).zip(first) {
            assert!(tracked.insert(*id, state(n)));
        }
        assert_eq!(tracked.remove(*first.first().unwrap()), Some(state(1)));
        assert!(tracked.insert(*last, state(99)));
        assert_eq!(tracked.aside_len.load(Ordering::Relaxed), 0, "the freed entry is taken");
        assert_eq!(tracked.get(*last), Some(state(99)));
    }

    #[test]
    fn a_registry_slot_reused_by_the_next_span_takes_the_same_place() {
        use tracing_subscriber::layer::{Identity, SubscriberExt};
        // A Registry frees a span's slot only under a layer, whose close guard clears it.
        let stack = tracing_subscriber::registry().with(Identity::new());
        let ids: Vec<u64> = tracing::subscriber::with_default(stack, || {
            (0..3)
                .map(|_| tracing::info_span!("again").entered().id().unwrap().into_u64())
                .collect()
        });
        let places: Vec<usize> = ids.iter().map(|id| place(*id)).collect();
        assert!(
            ids.iter().zip(ids.iter().skip(1)).all(|(a, b)| a != b),
            "a reused slot has a new generation: {ids:x?}"
        );
        assert!(
            places.iter().all(|p| Some(p) == places.first()),
            "and the same place, as SLOT_MASK drops the generation: {ids:x?}"
        );
    }

    #[test]
    fn spans_made_on_threads_at_once_each_keep_their_state() {
        let tracked = Tracked::new();
        std::thread::scope(|scope| {
            for thread in 0..4_u64 {
                let tracked = &tracked;
                scope.spawn(move || {
                    for n in 1..=1_000_u64 {
                        let id = thread << 32 | n;
                        assert!(tracked.insert(id, state(id)));
                        assert_eq!(tracked.get(id), Some(state(id)));
                        assert_eq!(tracked.remove(id), Some(state(id)));
                    }
                });
            }
        });
        assert_eq!(tracked.aside_len.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_span_past_its_taken_home_is_found_after_the_home_is_freed() {
        let tracked = Tracked::new();
        let [home, second, third] = colliding(3).try_into().unwrap();
        assert!(tracked.insert(home, state(1)));
        assert!(tracked.insert(second, state(2)), "past its home, taken by the first");
        assert_eq!(tracked.remove(home), Some(state(1)));
        assert_eq!(tracked.get(second), Some(state(2)), "found though its home is free");
        assert!(tracked.insert(third, state(3)), "the free home taken again");
        assert_eq!(tracked.get(third), Some(state(3)));
        assert_eq!(tracked.remove(second), Some(state(2)), "removed from past its home");
        assert_eq!(tracked.get(second), None);
        assert_eq!(tracked.get(third), Some(state(3)), "the home's span untouched");
    }
}
