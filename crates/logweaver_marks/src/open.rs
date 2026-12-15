//! The async spans still open: a table per thread that opened them, read by a writer to say what work is in flight.

use exact_units::Nanos;

use crate::args::{Args, Listed};
use crate::callsite::CallsiteId;
use crate::id::MarkId;
use crate::mark::Marker;
use crate::sync::lock;
use crate::thread;
use crate::trace::SpanTrace;

/// Async spans listed as open per thread that opened them ([`open_spans`]); one past it is recorded at its end all
/// the same, and counted ([`crate::Counts::unlisted`]).
pub const OPEN_SPANS_MAX: u16 = 1024;

/// An async span that has not ended: what it was opened with.
#[derive(Clone, Debug)]
pub struct OpenSpan {
    /// Its callsite.
    pub callsite: CallsiteId,
    /// When it started.
    pub start: Nanos<u64>,
    /// Its id: the thread that opened it and its number there.
    pub id: MarkId,
    /// The mark that caused it, if it was opened with one.
    pub cause: Option<MarkId>,
    /// The trace it was opened in; one set later comes with its record.
    pub trace: Option<SpanTrace>,
    pub(crate) args: Listed,
}

impl OpenSpan {
    /// The arguments it was opened with; those set later come with its record.
    pub fn args(&self) -> Args<'_> {
        Args::new(self.args.encoded())
    }

    /// Whether an argument it was opened with was left out.
    pub const fn args_lost(&self) -> bool {
        self.args.lost()
    }
}

/// Appends every async span of this process that is open now to `out`, thread by thread.
///
/// A span is listed from its opening until its end, the records of both being still in the buffers. At most
/// [`OPEN_SPANS_MAX`] per opening thread are listed ([`crate::Counts::unlisted`]).
pub fn open_spans(out: &mut Vec<OpenSpan>) {
    let mut threads = Vec::new();
    thread::threads(&mut threads);
    for buf in threads {
        out.extend(lock(&buf.open).slots.iter().flatten().cloned());
    }
}

/// A slot of a [`Table`].
pub(crate) type Slot = u16;

/// What the guard of a recorded async span holds, boxed.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) marker: Marker,
    /// Where its thread's table lists it; `None` when the table was full.
    pub(crate) slot: Option<Slot>,
    /// The trace it names: set on it, or that of the thread that opened it.
    pub(crate) trace: Option<SpanTrace>,
}

/// The open async spans one thread opened.
#[derive(Debug, Default)]
pub(crate) struct Table {
    slots: Vec<Option<OpenSpan>>,
    /// The slots of `slots` that hold none.
    free: Vec<Slot>,
    /// Boxes of ended spans, for the next ones: at most [`OPEN_SPANS_MAX`].
    #[expect(
        clippy::vec_box,
        reason = "a span takes its box as it is: without it each would allocate one"
    )]
    spare: Vec<Box<Held>>,
}

impl Table {
    /// Lists `span`; `None` when [`OPEN_SPANS_MAX`] are.
    pub(crate) fn add(&mut self, span: OpenSpan) -> Option<Slot> {
        if let Some(slot) = self.free.pop() {
            *self.slots.get_mut(usize::from(slot))? = Some(span);
            return Some(slot);
        }
        let slot = Slot::try_from(self.slots.len()).ok().filter(|s| *s < OPEN_SPANS_MAX)?;
        self.slots.push(Some(span));
        Some(slot)
    }

    /// The box of an ended span, if one is left.
    pub(crate) fn spare(&mut self) -> Option<Box<Held>> {
        self.spare.pop()
    }

    /// Takes the span `held` off the list, and its box for a next one.
    pub(crate) fn remove(&mut self, held: Box<Held>) {
        let slot = held.slot;
        if self.spare.len() < usize::from(OPEN_SPANS_MAX) {
            self.spare.push(held);
        }
        let Some(slot) = slot else {
            return;
        };
        let held = self.slots.get_mut(usize::from(slot)).and_then(Option::take);
        debug_assert!(held.is_some(), "a span holds its slot until it ends");
        if held.is_some() {
            self.free.push(slot);
        }
    }

    /// Whether no span is listed.
    pub(crate) fn is_empty(&self) -> bool {
        self.free.len() == self.slots.len()
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Seq;

    use super::*;
    use crate::args::ArgBuf;
    use crate::id::ThreadId;

    fn span(seq: u64) -> OpenSpan {
        OpenSpan {
            callsite: CallsiteId::new(1).unwrap(),
            start: Nanos::new(seq),
            id: MarkId {
                thread: ThreadId::new(1).unwrap(),
                seq: Seq::new(seq),
            },
            cause: None,
            trace: None,
            args: ArgBuf::new(false).listed(),
        }
    }

    fn held(slot: Slot) -> Box<Held> {
        Box::new(Held {
            marker: Marker { open: None },
            slot: Some(slot),
            trace: None,
        })
    }

    #[test]
    fn a_table_lists_its_most_and_takes_a_freed_slot_again() {
        let mut table = Table::default();
        assert!(table.is_empty(), "a new table lists none");
        for n in 0..OPEN_SPANS_MAX {
            assert_eq!(table.add(span(u64::from(n))), Some(n), "span {n} is listed");
        }
        assert_eq!(table.add(span(0)), None, "one past the most is not");
        table.remove(held(7));
        assert_eq!(table.add(span(9)), Some(7), "the slot of an ended span is taken again");
        for n in 0..OPEN_SPANS_MAX {
            table.remove(held(n));
        }
        assert!(table.is_empty(), "every span ended");
        assert_eq!(table.spare.len(), usize::from(OPEN_SPANS_MAX), "its boxes are bounded");
    }
}
