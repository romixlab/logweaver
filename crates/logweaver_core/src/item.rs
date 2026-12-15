//! A run's items: a record on its thread's track at its depth, and what the capture lost.

use exact_units::{Bytes, Count, Nanos, Seq, units};
use shrink_wrap::prelude::*;

use crate::{CallsiteId, MarkId, Record, SpanTrace, ThreadId, Tick};

/// A record as an item of the events track of its thread at its depth: what the track and the item's ends leave out.
///
/// A run holds one events track per thread and depth. The item's start and end are the record's, the track's
/// dimensions name its thread and depth, and this payload holds the rest ([`MarkItem::record`]).
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct MarkItem<'i> {
    /// Its callsite, whose definition the run's callsite track holds.
    pub callsite: CallsiteId,
    /// Its number on its thread, from 0 in the order its marks started; [`MarkId::seq`] of a cause names it.
    pub seq: Seq<units::Event, u64>,
    /// The record of another thread that caused it, if it names one.
    pub cause: Option<MarkId>,
    /// An argument did not fit into the capture's buffer and was left out.
    pub args_lost: bool,
    /// Its arguments, encoded as [`crate::Args`] reads them.
    pub args: RefVec<'i, u8>,
    /// The trace it names, as [`Record::trace`].
    #[since = "w1.5"]
    #[default = None]
    pub trace: Option<SpanTrace>,
}

impl<'i> MarkItem<'i> {
    /// The record this item holds, on the track of `thread` at `depth`, from `start` to `end`.
    pub fn record(&self, thread: ThreadId, depth: u16, (start, end): (Tick, Tick)) -> Record<'i> {
        Record {
            callsite: self.callsite,
            start,
            end,
            id: MarkId { thread, seq: self.seq },
            depth,
            cause: self.cause,
            args_lost: self.args_lost,
            args: self.args,
            trace: self.trace,
        }
    }
}

/// What the capture lost, as an instant of the run's loss track at the drain that saw it.
///
/// A thread with no records and no [`Loss::Thread`] was quiet; one with a [`Loss::Thread`] lost records in the gap
/// before its next record.
#[derive_shrink_wrap(
    owned(feature = "std"),
    derive(Clone, Debug, PartialEq, Eq),
    derive_borrowed(Copy),
    ww_repr = u4
)]
pub enum Loss<'i> {
    /// Records a thread dropped on a full buffer since the drain before.
    Thread {
        /// The thread, as its track's dimension names it.
        thread: ThreadId,
        /// Records dropped.
        dropped: Count<units::Record, u64>,
    },
    /// What the marks of the process lost since it started; written when it changed.
    Marks {
        /// Records dropped on a full buffer, or made after their thread's buffer was gone.
        dropped: Count<units::Record, u64>,
        /// Arguments left out of their record.
        args_lost: Count<units::Item, u64>,
        /// Records not made because too many callsites were registered before theirs.
        unregistered: Count<units::Record, u64>,
    },
    /// Records the writer took but could not write since it started: no track left for them, or the store refused
    /// them; written when it changed.
    Writer {
        /// Records not written.
        records: Count<units::Record, u64>,
    },
    /// Records of a target dropped past its byte budget since the drain before, on every thread.
    #[since = "w1.1"]
    Target {
        /// The target, as its callsites' definitions name it; `*` for the targets past the capture's limit, which
        /// share a budget.
        target: &'i str,
        /// Records dropped.
        dropped: Count<units::Record, u64>,
        /// Bytes the records dropped would have taken in the capture's buffers.
        bytes: Bytes<u64>,
    },
    /// Lines the echo did not write since it started: its queue was full, or its output refused them; written when
    /// it changed.
    #[since = "w1.4"]
    Echo {
        /// Lines not written.
        lines: Count<units::Line, u64>,
    },
    /// Round trips to peers the writer did not write since it started: its queue was full, the run held as many
    /// peers' maps as it may, or the trip's times went back; written when it changed.
    #[since = "w1.5"]
    RoundTrips {
        /// Round trips not written.
        trips: Count<units::Event, u64>,
    },
}

/// A replace of the filter, as an instant of the run's filter track at the time it was put in force.
///
/// The first one a run holds is the filter in force at the writer's first drain, so its number may be past 1. A run
/// holds none when the filter was never set.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct FilterChange<'i> {
    /// Its number in the process, from 1: a gap between two changes of a run means changes the capture lost.
    pub seq: Seq<units::Event, u64>,
    /// The filter put in force, as directives that parse back to it: `info,store=trace`.
    pub filter: &'i str,
    /// Who put it in force.
    pub origin: FilterOrigin,
}

/// Who replaced the filter.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq),
    sized,
    ww_repr = u4
)]
pub enum FilterOrigin {
    /// A call in the process: its start, or the application's own settings.
    Call,
    /// A tool or an agent from outside the process.
    Remote,
    /// An origin the writer did not know.
    Other,
}

/// A level boost put in force or ended, as an instant of the run's boost track at the time it changed.
///
/// A boost raises the filter for a time: everywhere, or inside the spans of one name and their children, on the
/// thread that opened each. While it is in force, a target's level is the finer of the filter's and the boost's. The
/// first changes a run holds are the boosts in force at the writer's first drain, so their numbers may be past 1.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq), ww_repr = u4)]
pub enum BoostChange<'i> {
    /// A boost put in force; its number names it in its end.
    Start {
        /// Its number in the process, from 1, counted with the ends: a gap means changes the capture lost.
        seq: Seq<units::Event, u64>,
        /// The raise, as directives that parse back to it: `ww_tape::read=trace`.
        filter: &'i str,
        /// The name of the spans it is in force inside; empty when it is in force everywhere.
        span: &'i str,
        /// How long it is in force from this change on, unless ended before.
        lasting: Nanos<u64>,
        /// Who put it in force.
        origin: FilterOrigin,
    },
    /// A boost ended: the filter without it is in force again.
    End {
        /// Its number in the process, counted with the starts.
        seq: Seq<units::Event, u64>,
        /// The number of the boost's start.
        boost: Seq<units::Event, u64>,
        /// Why it ended.
        why: BoostEnd,
    },
}

/// Why a boost ended.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq),
    ww_repr = u4
)]
pub enum BoostEnd {
    /// Its time ran out.
    Lapsed,
    /// A call ended it before its time: in the process, or from outside it.
    Ended {
        /// Who ended it.
        origin: FilterOrigin,
    },
}
