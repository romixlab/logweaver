//! Ids of the spans in [`crate::spans`]: above every id of a slot, from one counter, as they are made only when a
//! thread's slab is full or it has none.
//!
//! The state of such a span sits in one of [`SHARDS`] shards, read back from its id.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::slots::SLAB_IDS_MAX;

/// Shards of span state.
pub(crate) const SHARDS: usize = 64;

#[expect(
    clippy::as_conversions,
    reason = "a usize constant widens to u64, and `u64::from` is not const"
)]
const SHARDS_U64: u64 = SHARDS as u64;

/// The id of spans that are not recorded: above every id given.
pub(crate) const UNTRACKED: NonZeroU64 = NonZeroU64::MAX;

/// The next id of a span outside the slabs; taken only on that slow path.
static NEXT: AtomicU64 = AtomicU64::new(SLAB_IDS_MAX + 1);

/// A new id of a span outside the slabs; `None` once ids ran out.
pub(crate) fn next() -> Option<NonZeroU64> {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    NonZeroU64::new(id).filter(|id| *id < UNTRACKED)
}

/// The bits of an id that name its shard.
const SHARD_MASK: u64 = {
    assert!(SHARDS.is_power_of_two(), "a mask picks the shard");
    SHARDS_U64 - 1
};

/// The shard that holds the state of span `id`.
#[inline]
#[expect(clippy::as_conversions, reason = "masked below SHARDS, a usize")]
pub(crate) fn shard(id: NonZeroU64) -> usize {
    (id.get() & SHARD_MASK) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_lie_above_the_slots_and_spread_over_the_shards() {
        let ids: Vec<NonZeroU64> = (0..SHARDS).map(|_| next().unwrap()).collect();
        assert!(ids.iter().all(|id| id.get() > SLAB_IDS_MAX));
        let mut shards: Vec<usize> = ids.iter().map(|id| shard(*id)).collect();
        shards.sort_unstable();
        shards.dedup();
        assert_eq!(shards.len(), SHARDS, "one id in each shard");
    }
}
