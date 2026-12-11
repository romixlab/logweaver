//! Records in a thread's buffer: a fixed header, an optional cause and the arguments.
//!
//! The header is the start and the end in ns, the mark's number, the callsite id, the depth, the flags and the
//! length of the arguments, little-endian. The cause follows when its flag is set: a thread id and a mark number.
//! The layout lives only in memory between a mark and the drain.

use exact_units::{Nanos, Seq, units};

pub use crate::args::Args;
use crate::callsite::CallsiteId;
use crate::mark::MarkId;
use crate::thread::ThreadId;

/// Bytes of a record's header.
pub(crate) const HEADER_LEN: usize = 32;
/// Bytes of a cause.
pub(crate) const CAUSE_LEN: usize = 12;

const ARGS_LOST: u8 = 1;
const HAS_CAUSE: u8 = 2;

/// A record as a mark writes it into its thread's buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Header {
    pub(crate) start: Nanos<u64>,
    pub(crate) end: Nanos<u64>,
    pub(crate) seq: Seq<units::Event, u64>,
    pub(crate) callsite: CallsiteId,
    pub(crate) depth: u16,
    pub(crate) args_lost: bool,
    pub(crate) cause: Option<MarkId>,
}

impl Header {
    /// Bytes of this record with `args` bytes of arguments.
    #[inline]
    pub(crate) fn len(&self, args: usize) -> usize {
        let cause = if self.cause.is_some() { CAUSE_LEN } else { 0 };
        HEADER_LEN.saturating_add(cause).saturating_add(args)
    }

    /// Appends the record with `args` to `out`, which has room for it.
    #[inline]
    pub(crate) fn write(&self, args: &[u8], out: &mut Vec<u8>) {
        let mut head = [0_u8; HEADER_LEN];
        let flags = (if self.args_lost { ARGS_LOST } else { 0 }) | (if self.cause.is_some() { HAS_CAUSE } else { 0 });
        let args_len = u8::try_from(args.len()).unwrap_or(u8::MAX);
        debug_assert!(
            usize::from(args_len) == args.len(),
            "a guard's arguments fit a 1-byte length"
        );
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
        out.extend_from_slice(args.get(..usize::from(args_len)).unwrap_or_default());
    }
}

/// One recorded mark: a span or an instant of one thread.
#[derive(Clone, Debug)]
pub struct Mark<'a> {
    /// Its callsite, handed to the sink before the first mark of it.
    pub callsite: CallsiteId,
    /// When it started; an instant's time.
    pub start: Nanos<u64>,
    /// When it ended; an instant's time.
    pub end: Nanos<u64>,
    /// Its id: its thread and its number there.
    pub id: MarkId,
    /// How many spans of its thread were open around it.
    pub depth: u16,
    /// The mark of another thread that caused it, if it names one.
    pub cause: Option<MarkId>,
    /// An argument did not fit into the mark's [`crate::ARGS_MAX`] bytes or named a field past
    /// [`crate::FIELDS_MAX`], and was left out.
    pub args_lost: bool,
    /// Its arguments, in the order they were set.
    pub args: Args<'a>,
}

/// The records of one thread since the last drain, oldest first.
///
/// A record that does not read back ends the iteration; [`Records::broken`] then says so. That means a broken
/// invariant: only marks write the buffers.
#[derive(Clone, Debug)]
pub struct Records<'a> {
    rest: &'a [u8],
    thread: ThreadId,
    broken: bool,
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
        let (cause, rest) = if flags & HAS_CAUSE == 0 {
            (None, rest)
        } else {
            let (cause, rest) = rest.split_first_chunk::<CAUSE_LEN>()?;
            let (thread, seq) = cause.split_first_chunk::<4>()?;
            let seq: &[u8; 8] = seq.try_into().ok()?;
            let thread = ThreadId::new(u32::from_le_bytes(*thread))?;
            (
                Some(MarkId {
                    thread,
                    seq: Seq::new(u64::from_le_bytes(*seq)),
                }),
                rest,
            )
        };
        let (args, rest) = rest.split_at_checked(usize::from(args_len))?;
        self.rest = rest;
        Some(Mark {
            callsite: CallsiteId::new(u32::from_le_bytes(*callsite))?,
            start: Nanos::new(u64::from_le_bytes(*start)),
            end: Nanos::new(u64::from_le_bytes(*end)),
            id: MarkId {
                thread: self.thread,
                seq: Seq::<units::Event, u64>::new(u64::from_le_bytes(*seq)),
            },
            depth: u16::from_le_bytes(*depth),
            cause,
            args_lost: flags & ARGS_LOST != 0,
            args: Args::new(args),
        })
    }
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
