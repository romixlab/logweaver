//! Records: one span or instant of one thread, naming its callsite, with its arguments as saved.

use exact_units::{Seq, units::Event};
use shrink_wrap::prelude::*;

use crate::{Args, CallsiteId};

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
