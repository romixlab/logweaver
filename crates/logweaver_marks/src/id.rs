//! Ids of marking threads and of their marks, to name a mark as the cause of another.

use std::num::NonZeroU32;

use exact_units::{Seq, units};
pub use logweaver_core::{MARK_ID_SEQ_WIDTH, MARK_ID_THREAD_WIDTH};

/// A thread's number among the marking threads of this process, from 1 in the order they first marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId(NonZeroU32);

impl ThreadId {
    /// Its number.
    pub const fn get(self) -> u32 {
        self.0.get()
    }

    /// The id numbered `id`; `None` for 0.
    pub(crate) fn new(id: u32) -> Option<Self> {
        NonZeroU32::new(id).map(Self)
    }
}

/// A mark's id: its thread and its number there, to name it as the cause of a mark on another thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MarkId {
    /// The thread that made it.
    pub thread: ThreadId,
    /// Its number among its thread's marks, from 1.
    pub seq: Seq<units::Event, u64>,
}

impl MarkId {
    /// It packed in one `u64`, to keep in an atomic, as [`logweaver_core::MarkId::to_bits`] packs it; `None` when
    /// the thread number is wider than [`MARK_ID_THREAD_WIDTH`] or the seq wider than [`MARK_ID_SEQ_WIDTH`].
    // spirit-level: allow(exact-units-quantity) `to_bits` is std's name for a value's raw form (`f64::to_bits`); the u64 is a packed id, not a count of bits
    pub fn to_bits(self) -> Option<u64> {
        self.saved().to_bits()
    }

    /// The id that [`MarkId::to_bits`] packed in `packed`; `None` for a thread number of 0.
    pub fn from_bits(packed: u64) -> Option<Self> {
        let saved = logweaver_core::MarkId::from_bits(packed)?;
        Some(Self {
            thread: ThreadId::new(saved.thread.get())?,
            seq: saved.seq,
        })
    }

    /// The id as a run saves it.
    pub(crate) fn saved(self) -> logweaver_core::MarkId {
        logweaver_core::MarkId {
            thread: logweaver_core::ThreadId::from_nonzero(self.thread.0),
            seq: self.seq,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_id_round_trips_through_its_bits() {
        let mark = MarkId {
            thread: ThreadId::new(3).unwrap(),
            seq: Seq::new(7),
        };
        assert_eq!(MarkId::from_bits(mark.to_bits().unwrap()), Some(mark));
        assert_eq!(MarkId::from_bits(0), None);
    }
}
