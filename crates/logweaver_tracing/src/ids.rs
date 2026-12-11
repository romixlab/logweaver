//! Span ids from blocks of the calling thread: a thread takes the shared counter once every [`BLOCK_LEN`] spans.
//!
//! A thread keeps one shard of span state for its whole life, the next of [`SHARDS`] in the order threads make
//! their first span. An id is one more than a number of the thread's block times [`SHARDS`] plus the shard, so
//! the shard is read back from the id and threads that make spans at once use different shards.

use std::cell::Cell;
use std::num::NonZeroU64;
use std::sync::atomic::{AtomicU64, Ordering};

/// Ids in one thread's block.
const BLOCK_LEN: u64 = 1 << 10;

/// Shards of span state.
pub(crate) const SHARDS: usize = 64;

#[expect(
    clippy::as_conversions,
    reason = "a usize constant widens to u64, and `u64::from` is not const"
)]
const SHARDS_U64: u64 = SHARDS as u64;

/// The id of spans that are not recorded: above every id a block gives.
pub(crate) const UNTRACKED: NonZeroU64 = NonZeroU64::MAX;

static NEXT_BLOCK: AtomicU64 = AtomicU64::new(0);
static NEXT_SHARD: AtomicU64 = AtomicU64::new(0);

/// The next number of the calling thread's block, the end of the block and the thread's shard.
#[derive(Clone, Copy)]
struct Block {
    next: u64,
    end: u64,
    shard: Option<u64>,
}

// spirit-level: allow(thread-local-state) the calling thread's block of span ids: only that thread's new spans take from it
thread_local! {
    static BLOCK: Cell<Block> = const { Cell::new(Block { next: 0, end: 0, shard: None }) };
}

/// A new span id; `None` once ids ran out, after 2^58 spans, or while the thread is torn down.
#[inline]
pub(crate) fn next() -> Option<NonZeroU64> {
    BLOCK
        .try_with(|block| {
            let mut b = block.get();
            if b.next >= b.end {
                b = take_block(b)?;
            }
            let shard = b.shard?;
            let id = b.next.checked_mul(SHARDS_U64)?.checked_add(shard)?.checked_add(1)?;
            b.next = b.next.checked_add(1)?;
            block.set(b);
            NonZeroU64::new(id).filter(|id| *id < UNTRACKED)
        })
        .ok()
        .flatten()
}

#[cold]
fn take_block(old: Block) -> Option<Block> {
    let shard = old
        .shard
        .unwrap_or_else(|| NEXT_SHARD.fetch_add(1, Ordering::Relaxed) % SHARDS_U64);
    let block = NEXT_BLOCK.fetch_add(1, Ordering::Relaxed);
    let next = block.checked_mul(BLOCK_LEN)?;
    let end = next.checked_add(BLOCK_LEN)?;
    Some(Block {
        next,
        end,
        shard: Some(shard),
    })
}

/// The shard that holds the state of span `id`.
#[inline]
pub(crate) fn shard(id: NonZeroU64) -> usize {
    // The remainder is below SHARDS, which fits a usize.
    usize::try_from(id.get().saturating_sub(1) % SHARDS_U64).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_keeps_its_shard_across_blocks() {
        let first = next().unwrap();
        let ids: Vec<NonZeroU64> = (0..BLOCK_LEN * 2).map(|_| next().unwrap()).collect();
        assert!(
            ids.iter().all(|id| shard(*id) == shard(first)),
            "one shard for every block"
        );
        let mut sorted = ids.clone();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "no id twice");
        let other = std::thread::spawn(|| next().unwrap()).join().unwrap();
        assert_ne!(shard(other), shard(first), "another thread has another shard");
        assert_ne!(other, first, "and other ids");
    }
}
