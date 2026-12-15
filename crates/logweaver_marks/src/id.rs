//! Ids of marking threads and of their marks, to name a mark as the cause of another.

use std::num::NonZeroU32;

use exact_units::{Fixed, Seq, prefix, units};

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

/// Width of a [`MarkId`]'s thread number in [`MarkId::to_bits`]: the high bits.
pub const MARK_ID_THREAD_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(20);

/// Width of a [`MarkId`]'s seq in [`MarkId::to_bits`]: the low bits.
pub const MARK_ID_SEQ_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(u64::BITS - MARK_ID_THREAD_WIDTH.get());

impl MarkId {
    /// It packed in one `u64`, to keep in an atomic: the thread number above [`MARK_ID_SEQ_WIDTH`] of seq; `None`
    /// when the thread number is wider than [`MARK_ID_THREAD_WIDTH`] or the seq wider than [`MARK_ID_SEQ_WIDTH`].
    // spirit-level: allow(exact-units-quantity) `to_bits` is std's name for a value's raw form (`f64::to_bits`); the u64 is a packed id, not a count of bits
    pub fn to_bits(self) -> Option<u64> {
        let thread = u64::from(self.thread.get());
        let seq = self.seq.get();
        if thread >> MARK_ID_THREAD_WIDTH.get() != 0 || seq >> MARK_ID_SEQ_WIDTH.get() != 0 {
            return None;
        }
        Some(thread << MARK_ID_SEQ_WIDTH.get() | seq)
    }

    /// The id that [`MarkId::to_bits`] packed in `packed`; `None` for a thread number of 0.
    pub fn from_bits(packed: u64) -> Option<Self> {
        let thread = u32::try_from(packed >> MARK_ID_SEQ_WIDTH.get()).ok()?;
        Some(Self {
            thread: ThreadId::new(thread)?,
            seq: Seq::new(packed & (u64::MAX >> MARK_ID_THREAD_WIDTH.get())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(thread: u32, seq: u64) -> MarkId {
        MarkId {
            thread: ThreadId::new(thread).unwrap(),
            seq: Seq::new(seq),
        }
    }

    #[test]
    fn a_mark_id_round_trips_through_its_bits_at_the_edges() {
        let thread_max = (1 << MARK_ID_THREAD_WIDTH.get()) - 1;
        let seq_max = (1 << MARK_ID_SEQ_WIDTH.get()) - 1;
        for mark in [
            id(1, 0),
            id(1, 1),
            id(thread_max, 0),
            id(1, seq_max),
            id(thread_max, seq_max),
        ] {
            let bits = mark.to_bits().unwrap();
            assert_eq!(MarkId::from_bits(bits), Some(mark));
        }
        assert_eq!(id(thread_max, seq_max).to_bits(), Some(u64::MAX));
    }

    #[test]
    fn a_mark_id_past_its_bits_has_none() {
        assert_eq!(id(1 << MARK_ID_THREAD_WIDTH.get(), 1).to_bits(), None);
        assert_eq!(id(u32::MAX, 1).to_bits(), None);
        assert_eq!(id(1, 1 << MARK_ID_SEQ_WIDTH.get()).to_bits(), None);
        assert_eq!(id(1, u64::MAX).to_bits(), None);
    }

    #[test]
    fn bits_without_a_thread_are_no_mark_id() {
        assert_eq!(MarkId::from_bits(0), None);
        assert_eq!(MarkId::from_bits(1 << MARK_ID_SEQ_WIDTH.get().saturating_sub(1)), None);
    }
}
