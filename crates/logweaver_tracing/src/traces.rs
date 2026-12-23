//! The W3C trace a `tracing` span belongs to, from its creation until it closes.
//!
//! The mark of each enter records the trace when its thread is not in it already, so a future polled on other threads
//! and a span spawned from inside another stay in the trace of the work that made them.

use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use logweaver_marks::trace::{self, SpanId, TraceContext, TraceFlags, TraceId, parse_traceparent};
use logweaver_marks::{MarkId, Marker};
use tracing_core::field::{Field, Visit};

/// The field of a span that names the context it continues, as `traceparent` text.
pub(crate) const FIELD: &str = "traceparent";

/// The trace a new span gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trace {
    /// None.
    Without,
    /// A new one, which starts at the span's first enter.
    Starts,
    /// The one of this context, whose span is its parent.
    In(TraceContext),
}

/// What the state word of a [`Cell`] says.
const WITHOUT: u64 = 0;
const STARTS: u64 = 1;
/// A thread writes the words.
const WRITING: u64 = 2;
/// The words hold a context; its flags are in the byte above.
const IN: u64 = 3;
const FLAGS_SHIFT: u32 = 8;
const STATE_MASK: u64 = 0xFF;

/// A span's [`Trace`] in atomics, read by any thread without a lock; a span without one costs one load an enter.
#[derive(Debug, Default)]
pub(crate) struct Cell {
    state: AtomicU64,
    high: AtomicU64,
    low: AtomicU64,
    parent: AtomicU64,
}

impl Cell {
    /// Sets the trace of a new span, whose id no other thread knows yet.
    #[inline]
    pub(crate) fn set(&self, trace: Trace) {
        match trace {
            Trace::Without => self.state.store(WITHOUT, Ordering::Relaxed),
            Trace::Starts => self.state.store(STARTS, Ordering::Relaxed),
            Trace::In(context) => self.write(context),
        }
    }

    fn write(&self, context: TraceContext) {
        let (high, low) = context.trace_id.0.split_at(8);
        self.high.store(word(high), Ordering::Relaxed);
        self.low.store(word(low), Ordering::Relaxed);
        self.parent.store(word(&context.parent_id.0), Ordering::Relaxed);
        self.state
            .store(IN | u64::from(context.flags.0) << FLAGS_SHIFT, Ordering::Release);
    }

    /// Its context, once it is in a trace.
    #[inline]
    pub(crate) fn context(&self) -> Option<TraceContext> {
        let state = self.state.load(Ordering::Acquire);
        if state & STATE_MASK != IN {
            return None;
        }
        let mut id = [0_u8; 16];
        let (high, low) = id.split_at_mut(8);
        high.copy_from_slice(&self.high.load(Ordering::Relaxed).to_be_bytes());
        low.copy_from_slice(&self.low.load(Ordering::Relaxed).to_be_bytes());
        Some(TraceContext {
            trace_id: TraceId(id),
            parent_id: SpanId(self.parent.load(Ordering::Relaxed).to_be_bytes()),
            flags: TraceFlags(u8::try_from(state >> FLAGS_SHIFT).unwrap_or_default()),
        })
    }

    /// Brings `mark`, the span's mark of this enter, into the span's trace.
    ///
    /// A new trace starts at the span's first mark, and its later marks name that one as their parent. Of two threads
    /// that enter a span for the first time at once, one starts the trace and the other's mark has none.
    #[inline]
    pub(crate) fn enter(&self, mark: &mut Marker) {
        if self.state.load(Ordering::Relaxed) != WITHOUT {
            self.enter_traced(mark);
        }
    }

    fn enter_traced(&self, mark: &mut Marker) {
        if let Some(context) = self.context() {
            if trace::current().is_none_or(|c| c.trace_id != context.trace_id) {
                mark.trace_parent(Some(&context));
            }
            return;
        }
        // A mark that is off starts nothing: the span's next one does.
        if mark.id().is_none()
            || self
                .state
                .compare_exchange(STARTS, WRITING, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        match mark.new_trace().context() {
            Some(context) => self.write(context),
            None => self.state.store(STARTS, Ordering::Relaxed),
        }
    }
}

/// Up to 8 bytes as a big-endian word.
fn word(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |word, byte| word << 8 | u64::from(*byte))
}

/// The context a child hands to the marks of its own: `context` with `mark`, its parent's, as the span before it.
pub(crate) fn below(context: TraceContext, mark: Option<MarkId>) -> TraceContext {
    TraceContext {
        parent_id: mark.and_then(trace::span_id).unwrap_or(context.parent_id),
        ..context
    }
}

/// The trace of a root span while roots are traced: that of the context `TRACEPARENT` gave this process, or a new one.
pub(crate) fn root() -> Trace {
    static PROCESS: OnceLock<Option<TraceContext>> = OnceLock::new();
    // Text that is no context starts a new trace, as the standard asks of a header.
    PROCESS
        .get_or_init(|| trace::from_env().ok().flatten())
        .map_or(Trace::Starts, Trace::In)
}

/// Finds the context in a span's field [`FIELD`]; text that is none is as if the field were not there.
#[derive(Default)]
pub(crate) struct Remote(pub(crate) Option<TraceContext>);

impl Visit for Remote {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == FIELD {
            self.0 = parse_traceparent(value).ok();
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == FIELD {
            self.record_str(field, logweaver_marks::Text::format(format_args!("{value:?}")).as_str());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_gives_its_context_back() {
        let context = parse_traceparent("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01").unwrap();
        let cell = Cell::default();
        assert_eq!(cell.context(), None);
        cell.set(Trace::In(context));
        assert_eq!(cell.context(), Some(context));
        cell.set(Trace::Starts);
        assert_eq!(cell.context(), None, "a trace that has not started has no context");
    }
}
