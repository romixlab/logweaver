//! Records in a thread's buffer: a fixed header, an optional cause and the arguments.
//!
//! The header is the start and the end in ns, the mark's number, the callsite id, the depth, the flags and the
//! length of the arguments, little-endian; past 255 the length's low byte, its high byte then right before the
//! arguments, when its flag is set. The cause follows when its flag is set: a thread id and a mark number. An
//! async span's opening thread follows that, when its flag is set, and the trace a span names follows that, when its
//! flag is set: the trace id, the parent span's id (0 for none) and the trace flags.
//! The layout lives only in memory between a mark and the drain.

use exact_units::{Nanos, Seq, units};

pub use crate::args::Args;
use crate::callsite::CallsiteId;
use crate::id::{MarkId, ThreadId};
use logweaver_core::{SpanId, SpanTrace, TraceFlags, TraceId};

/// Bytes of a record's header.
pub(crate) const HEADER_LEN: usize = 32;
/// Bytes of a cause.
pub(crate) const CAUSE_LEN: usize = 12;

const ARGS_LOST: u8 = 1;
const HAS_CAUSE: u8 = 2;
const ASYNC: u8 = 4;
const DROPPED: u8 = 8;
const TRACED: u8 = 16;
const LONG: u8 = 32;

/// Whether `args` bytes of arguments take a second byte of length.
#[inline]
fn is_long(args: usize) -> bool {
    args > usize::from(u8::MAX)
}

/// Bytes of an async span's opening thread.
const OPENER_LEN: usize = 4;
/// Bytes of the trace a span names.
const TRACE_LEN: usize = 25;

/// How an async span came to its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AsyncEnd {
    /// Its work ended it ([`crate::AsyncSpan::end`]).
    Ended,
    /// Its guard was dropped before that.
    Dropped,
}

/// An async span's own part of its record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EndedAsync {
    /// The thread that opened it.
    pub(crate) opener: ThreadId,
    pub(crate) end: AsyncEnd,
}

/// A record as a mark writes it into its thread's buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header<'t> {
    pub(crate) start: Nanos<u64>,
    pub(crate) end: Nanos<u64>,
    pub(crate) seq: Seq<units::Event, u64>,
    pub(crate) callsite: CallsiteId,
    pub(crate) depth: u16,
    pub(crate) args_lost: bool,
    pub(crate) cause: Option<MarkId>,
    /// What only an async span has.
    pub(crate) asynchronous: Option<EndedAsync>,
    /// The trace it names, for a span that starts or continues one.
    pub(crate) trace: Option<&'t SpanTrace>,
}

impl Header<'_> {
    /// Bytes of this record with `args` bytes of arguments.
    #[inline]
    pub(crate) fn len(&self, args: usize) -> usize {
        let cause = if self.cause.is_some() { CAUSE_LEN } else { 0 };
        let opener = if self.asynchronous.is_some() { OPENER_LEN } else { 0 };
        let trace = if self.trace.is_some() { TRACE_LEN } else { 0 };
        HEADER_LEN
            .saturating_add(cause)
            .saturating_add(opener)
            .saturating_add(trace)
            .saturating_add(usize::from(is_long(args)))
            .saturating_add(args)
    }

    /// Appends the record with `args` to `out`, which has room for it.
    ///
    /// Inlined into each kind of record, so that one with no trace or async part keeps no code for them.
    #[inline(always)]
    pub(crate) fn write(&self, args: &[u8], out: &mut Vec<u8>) {
        let mut head = [0_u8; HEADER_LEN];
        let asynchronous = match self.asynchronous {
            None => 0,
            Some(EndedAsync {
                end: AsyncEnd::Ended, ..
            }) => ASYNC,
            Some(EndedAsync {
                end: AsyncEnd::Dropped, ..
            }) => ASYNC | DROPPED,
        };
        let flags = (if self.args_lost { ARGS_LOST } else { 0 })
            | (if self.cause.is_some() { HAS_CAUSE } else { 0 })
            | (if self.trace.is_some() { TRACED } else { 0 })
            | (if is_long(args.len()) { LONG } else { 0 })
            | asynchronous;
        debug_assert!(
            u16::try_from(args.len()).is_ok(),
            "a guard's arguments fit a 2-byte length"
        );
        let [args_len, args_high, ..] = args.len().to_le_bytes();
        let parts: [&[u8]; 7] = [
            &self.start.get().to_le_bytes(),
            &self.end.get().to_le_bytes(),
            &self.seq.get().to_le_bytes(),
            &self.callsite.get().to_le_bytes(),
            &self.depth.to_le_bytes(),
            &[flags],
            &[args_len],
        ];
        let mut at = head.as_mut_slice();
        for part in parts {
            let (slot, rest) = at.split_at_mut(part.len());
            slot.copy_from_slice(part);
            at = rest;
        }
        out.extend_from_slice(&head);
        if let Some(cause) = self.cause {
            out.extend_from_slice(&cause.thread.get().to_le_bytes());
            out.extend_from_slice(&cause.seq.get().to_le_bytes());
        }
        if let Some(ended) = self.asynchronous {
            out.extend_from_slice(&ended.opener.get().to_le_bytes());
        }
        if let Some(trace) = self.trace {
            out.extend_from_slice(&trace.trace_id.0);
            out.extend_from_slice(&trace.parent.map_or([0; 8], |p| p.0));
            out.push(trace.flags.0);
        }
        if is_long(args.len()) {
            out.push(args_high);
        }
        out.extend_from_slice(args);
    }
}

/// One recorded mark: a span or an instant of one thread, or an async span.
#[derive(Clone, Debug)]
pub struct Mark<'a> {
    /// Its callsite, handed to the sink before the first mark of it.
    pub callsite: CallsiteId,
    /// When it started; an instant's time.
    pub start: Nanos<u64>,
    /// When it ended; an instant's time.
    pub end: Nanos<u64>,
    /// Its id: its thread, for an async span the one that opened it, and its number there.
    pub id: MarkId,
    /// How many spans of its thread were open around it; 0 for an async span.
    pub depth: u16,
    /// The mark of another thread that caused it, if it names one.
    pub cause: Option<MarkId>,
    /// How it ended, for an async span ([`crate::AsyncSpan`]); `None` for a mark of one thread.
    pub async_end: Option<AsyncEnd>,
    /// An argument did not fit into the mark's [`crate::ARGS_MAX`] bytes ([`crate::ARGS_WIDE_MAX`] for a warn or
    /// error mark) and was cut or left out, or named a field past [`crate::FIELDS_MAX`] and was left out.
    pub args_lost: bool,
    /// Its arguments, in the order they were set.
    pub args: Args<'a>,
    /// The trace it names: it starts one or continues one handed on to it ([`crate::trace`](mod@crate::trace)).
    pub trace: Option<SpanTrace>,
}

/// The records of one thread since the last drain, oldest first; an async span is among those of the thread it ended
/// on.
///
/// A record that does not read back ends the iteration; [`Records::broken`] then says so. That means a broken
/// invariant: only marks write the buffers.
#[derive(Clone)]
pub struct Records<'a> {
    rest: &'a [u8],
    thread: ThreadId,
    broken: bool,
}

/// Shows how many bytes are left, not the bytes: they may hold a secret value.
impl std::fmt::Debug for Records<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Records")
            .field("rest", &self.rest.len())
            .field("thread", &self.thread)
            .field("broken", &self.broken)
            .finish()
    }
}

impl<'a> Records<'a> {
    pub(crate) const fn new(encoded: &'a [u8], thread: ThreadId) -> Self {
        Self {
            rest: encoded,
            thread,
            broken: false,
        }
    }

    /// Whether a record did not read back and ended the iteration early.
    pub const fn broken(&self) -> bool {
        self.broken
    }

    fn read(&mut self) -> Option<Mark<'a>> {
        let (head, rest) = self.rest.split_first_chunk::<HEADER_LEN>()?;
        let (start, head) = head.split_first_chunk::<8>()?;
        let (end, head) = head.split_first_chunk::<8>()?;
        let (seq, head) = head.split_first_chunk::<8>()?;
        let (callsite, head) = head.split_first_chunk::<4>()?;
        let (depth, head) = head.split_first_chunk::<2>()?;
        let &[flags, args_len] = head.first_chunk::<2>()?;
        let (cause, rest) = read_cause(flags, rest)?;
        let (asynchronous, rest) = read_async(flags, rest)?;
        let (trace, rest) = read_trace(flags, rest)?;
        let (args_high, rest) = if flags & LONG == 0 {
            (0, rest)
        } else {
            rest.split_first().map(|(h, r)| (*h, r))?
        };
        let (args, rest) = rest.split_at_checked(usize::from(u16::from_le_bytes([args_len, args_high])))?;
        self.rest = rest;
        Some(Mark {
            callsite: CallsiteId::new(u32::from_le_bytes(*callsite))?,
            start: Nanos::new(u64::from_le_bytes(*start)),
            end: Nanos::new(u64::from_le_bytes(*end)),
            id: MarkId {
                thread: asynchronous.map_or(self.thread, |ended| ended.opener),
                seq: Seq::<units::Event, u64>::new(u64::from_le_bytes(*seq)),
            },
            depth: u16::from_le_bytes(*depth),
            cause,
            async_end: asynchronous.map(|ended| ended.end),
            args_lost: flags & ARGS_LOST != 0,
            args: Args::new(args),
            trace,
        })
    }
}

/// The cause at the front of `rest`, when `flags` say one is there, and what follows it; `None` when it is cut short.
#[inline]
fn read_cause(flags: u8, rest: &[u8]) -> Option<(Option<MarkId>, &[u8])> {
    if flags & HAS_CAUSE == 0 {
        return Some((None, rest));
    }
    let (cause, rest) = rest.split_first_chunk::<CAUSE_LEN>()?;
    let (thread, seq) = cause.split_first_chunk::<4>()?;
    let seq: &[u8; 8] = seq.try_into().ok()?;
    let cause = MarkId {
        thread: ThreadId::new(u32::from_le_bytes(*thread))?,
        seq: Seq::new(u64::from_le_bytes(*seq)),
    };
    Some((Some(cause), rest))
}

/// An async span's own part at the front of `rest`, as [`read_cause`] reads a cause.
#[inline]
fn read_async(flags: u8, rest: &[u8]) -> Option<(Option<EndedAsync>, &[u8])> {
    if flags & ASYNC == 0 {
        return Some((None, rest));
    }
    let (opener, rest) = rest.split_first_chunk::<OPENER_LEN>()?;
    let end = if flags & DROPPED == 0 {
        AsyncEnd::Ended
    } else {
        AsyncEnd::Dropped
    };
    let opener = ThreadId::new(u32::from_le_bytes(*opener))?;
    Some((Some(EndedAsync { opener, end }), rest))
}

/// The trace at the front of `rest`, as [`read_cause`] reads a cause.
#[inline]
fn read_trace(flags: u8, rest: &[u8]) -> Option<(Option<SpanTrace>, &[u8])> {
    if flags & TRACED == 0 {
        return Some((None, rest));
    }
    let (trace, rest) = rest.split_first_chunk::<TRACE_LEN>()?;
    let (trace_id, trace) = trace.split_first_chunk::<16>()?;
    let (parent, trace) = trace.split_first_chunk::<8>()?;
    let &[trace_flags] = trace.first_chunk::<1>()?;
    let trace = SpanTrace {
        trace_id: TraceId(*trace_id),
        parent: (*parent != [0; 8]).then_some(SpanId(*parent)),
        flags: TraceFlags(trace_flags),
    };
    Some((Some(trace), rest))
}

impl<'a> Iterator for Records<'a> {
    type Item = Mark<'a>;

    fn next(&mut self) -> Option<Mark<'a>> {
        if self.rest.is_empty() || self.broken {
            return None;
        }
        let mark = self.read();
        if mark.is_none() {
            self.broken = true;
        }
        mark
    }
}
