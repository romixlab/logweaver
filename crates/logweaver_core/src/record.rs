//! Records: one span or instant of one thread, naming its callsite, with its arguments as saved.

use exact_units::{Fixed, Seq, prefix, units, units::Event};
use shrink_wrap::prelude::*;

use crate::{Args, CallsiteId, SpanTrace};

/// A point on the run's clock, counted in its ticks; the run names the clock and its rate.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash),
    transparent
)]
pub struct Tick(pub u64);

/// A thread's number in a run, from 1.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash),
    transparent,
    validate = ThreadId::validate
)]
pub struct ThreadId(u32);

impl ThreadId {
    /// The thread numbered `id`; `None` for 0, which no thread has.
    pub const fn new(id: u32) -> Option<Self> {
        if id == 0 { None } else { Some(Self(id)) }
    }

    /// The thread numbered `id`.
    pub const fn from_nonzero(id: core::num::NonZeroU32) -> Self {
        Self(id.get())
    }

    /// Its number.
    pub const fn get(self) -> u32 {
        self.0
    }

    fn validate(&self) -> Result<(), ShrinkWrapError> {
        if self.0 == 0 {
            Err(ShrinkWrapError::SubtypeOutOfRange)
        } else {
            Ok(())
        }
    }
}

/// A record's identity in its run: its thread and its number there.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash),
    sized
)]
pub struct MarkId {
    /// The thread that made it.
    pub thread: ThreadId,
    /// Its number on that thread, from 0 in the order its marks started.
    pub seq: Seq<Event, u64>,
}

/// Width of a [`MarkId`]'s thread number in [`MarkId::to_bits`]: the high bits.
pub const MARK_ID_THREAD_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(20);

/// Width of a [`MarkId`]'s seq in [`MarkId::to_bits`]: the low bits.
pub const MARK_ID_SEQ_WIDTH: Fixed<units::Bit, prefix::One, u32> = Fixed::new(u64::BITS - MARK_ID_THREAD_WIDTH.get());

impl MarkId {
    /// It packed in one `u64`: the thread number above [`MARK_ID_SEQ_WIDTH`] of seq; `None` when the thread number is
    /// wider than [`MARK_ID_THREAD_WIDTH`] or the seq wider than [`MARK_ID_SEQ_WIDTH`].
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

/// One span or instant of one thread.
///
/// Its arguments stay as the capture encoded them: [`Record::args`] reads them without the callsite's definition.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct Record<'i> {
    /// Its callsite, whose definition the run holds before this record.
    pub callsite: CallsiteId,
    /// When it started; an instant's time.
    pub start: Tick,
    /// When it ended; an instant's time.
    pub end: Tick,
    /// Its thread and its number there.
    pub id: MarkId,
    /// How many spans of its thread were open around it.
    pub depth: u16,
    /// The record of another thread that caused it, if it names one.
    pub cause: Option<MarkId>,
    /// An argument did not fit into the capture's buffer and was left out.
    pub args_lost: bool,
    /// Its arguments, encoded as [`Args`] reads them.
    pub args: RefVec<'i, u8>,
    /// The trace it names: it starts one in its process or continues one handed on to it. The spans nested in it
    /// and those it caused belong to that trace too.
    #[since = "w1.5"]
    #[default = None]
    pub trace: Option<SpanTrace>,
}

impl Record<'_> {
    /// Its arguments, in the order they were set.
    pub fn args(&self) -> Args<'_> {
        Args::new(self.args.as_slice())
    }
}

#[cfg(feature = "std")]
impl RecordOwned {
    /// Its arguments, in the order they were set.
    pub fn args(&self) -> Args<'_> {
        Args::new(&self.args)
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
