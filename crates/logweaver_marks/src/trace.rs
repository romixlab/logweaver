//! Trace ids of spans: the span ids of this process, the traces its threads are in, and the context handed on.
//!
//! A span's id is its mark's id XOR the process's key ([`span_ids`]), so it costs a mark nothing. A span starts a
//! trace ([`Marker::new_trace`](crate::Marker::new_trace)) or continues one handed on from another process or thread
//! ([`Marker::trace_parent`](crate::Marker::trace_parent)); the spans nested in it on its thread belong to it. Such a
//! span records its trace ([`logweaver_core::SpanTrace`]); the spans nested in it record nothing more, as a reader
//! places them by their thread and depth. [`Marker::context`](crate::Marker::context) gives the context a span hands
//! on: in an HTTP header or the `TRACEPARENT` variable as [`TraceParent`] text, or in WireWeaver's `CallContext::trace`
//! as it is.
//!
//! ```
//! use logweaver_marks::trace;
//! # logweaver_marks::set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
//!
//! let mut request = logweaver_marks::span!("request");
//! request.new_trace();
//! let handed_on = request.context().unwrap();
//! assert_eq!(trace::current(), Some(handed_on));
//! ```
//!
//! # Carriers
//!
//! | Carrier | The caller sets | The callee's span takes |
//! |---|---|---|
//! | HTTP | header [`TRACEPARENT_HEADER`]: `TraceParent(context).to_string()` | [`parse_traceparent`] of the header |
//! | WireWeaver call | `CallContext::local().with_trace(context)`, then the call | `CallContext::trace` |
//! | child process | variable [`TRACEPARENT_ENV`]: `TraceParent(context).to_string()` | [`from_env`] |
//! | queue message | a field `trace: Option<TraceContext>` | the field |
//!
//! [`TraceContext`] is a WireWeaver type, so a message saved or sent with `shrink_wrap` carries the field as it is.
//! The callee hands it to [`Marker::trace_parent`](crate::Marker::trace_parent) of its span:
//!
//! ```
//! use logweaver_marks::trace::TraceContext;
//! # logweaver_marks::set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
//!
//! struct Job {
//!     piece: u64,
//!     trace: Option<TraceContext>,
//! }
//!
//! let (queue, jobs) = std::sync::mpsc::sync_channel(4);
//! let mut send = logweaver_marks::span!("job.send");
//! queue.send(Job { piece: 7, trace: send.context() }).unwrap();
//! let job = jobs.recv().unwrap();
//! let mut run = logweaver_marks::span!("job.run", piece = job.piece);
//! run.trace_parent(job.trace.as_ref());
//! assert_eq!(run.context().map(|c| c.trace_id), job.trace.map(|c| c.trace_id));
//! ```

use std::cell::RefCell;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Count, units};
pub use logweaver_core::{
    SpanId, SpanIds, SpanTrace, TRACEPARENT_ENV, TRACEPARENT_HEADER, TraceContext, TraceFlags, TraceId, TraceParent,
    TraceParentError, parse_traceparent,
};

use crate::counts::count_untraced;
use crate::id::{MARK_ID_THREAD_WIDTH, MarkId};

/// Traces a thread is in at once: spans that start or continue one, nested, and the async span it polls. A span
/// past it records no trace ([`crate::Counts::untraced`]).
pub const TRACES_NESTED_MAX: Count<units::Item, u8> = Count::new(16);

/// A trace a thread is in, and the span that brought it there.
#[derive(Clone, Copy, Debug)]
struct Entry {
    /// The span: a span of this thread that starts or continues the trace, or the async span it polls.
    span: MarkId,
    trace: SpanTrace,
}

// spirit-level: allow(thread-local-state) the trace a thread is in follows its own spans, as their depth does, and only its own marks change it
thread_local! {
    /// The traces the calling thread is in, innermost last: owned by this module, which keeps them nested as the
    /// spans that bring them are.
    static TRACES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// How the spans of this process give their ids: its key, picked at random at its first use.
pub fn span_ids() -> SpanIds {
    static KEY: OnceLock<u64> = OnceLock::new();
    SpanIds {
        key: *KEY.get_or_init(|| random() >> MARK_ID_THREAD_WIDTH.get()),
    }
}

/// The span id of `mark` in this process; `None` when its id is too wide to pack ([`MarkId::to_bits`]).
pub fn span_id(mark: MarkId) -> Option<SpanId> {
    span_ids().span_id(mark.saved())
}

/// The context a span made now on the calling thread would continue: the trace it is in and the span that brought
/// it there; `None` outside a trace.
///
/// Inside a span that starts or continues a trace it names that span, and while an async span with a trace is
/// polled ([`crate::AsyncSpan::in_future`]) it names the async span. A span nested deeper hands on itself with
/// [`Marker::context`](crate::Marker::context).
pub fn current() -> Option<TraceContext> {
    let entry = top()?;
    Some(entry.trace.context(span_id(entry.span)?))
}

/// The context `TRACEPARENT` hands this process; `Ok(None)` when it is not set.
///
/// # Errors
///
/// When it is set to text that is not a `traceparent` ([`parse_traceparent`]), or is not Unicode
/// ([`TraceParentError::Hex`]).
pub fn from_env() -> Result<Option<TraceContext>, TraceParentError> {
    match std::env::var(TRACEPARENT_ENV) {
        Ok(text) => parse_traceparent(&text).map(Some),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(TraceParentError::Hex),
    }
}

/// The trace a span continues from `parent`, handed on by another span.
pub(crate) const fn continuing(parent: TraceContext) -> SpanTrace {
    SpanTrace {
        trace_id: parent.trace_id,
        parent: Some(parent.parent_id),
        flags: parent.flags,
    }
}

/// A trace that starts at a span: a new random id, sampled, as the span is recorded.
pub(crate) fn fresh() -> SpanTrace {
    let mut id = [0_u8; 16];
    let (high, low) = id.split_at_mut(8);
    high.copy_from_slice(&random().to_be_bytes());
    low.copy_from_slice(&random().to_be_bytes());
    if id == [0; 16] {
        id = [1; 16];
    }
    SpanTrace {
        trace_id: TraceId(id),
        parent: None,
        flags: TraceFlags::SAMPLED,
    }
}

/// The trace `span` brought the calling thread into, if it is still in it.
pub(crate) fn of(span: MarkId) -> Option<SpanTrace> {
    TRACES
        .try_with(|t| t.borrow().iter().rev().find(|e| e.span == span).map(|e| e.trace))
        .ok()
        .flatten()
}

/// Brings the calling thread into `trace` until [`end`] for `span`, or sets the trace `span` brought it into.
/// False when [`TRACES_NESTED_MAX`] traces are open; that is counted.
pub(crate) fn begin(span: MarkId, trace: SpanTrace) -> bool {
    let begun = TRACES.try_with(|t| {
        let mut traces = t.borrow_mut();
        if let Some(entry) = traces.iter_mut().rev().find(|e| e.span == span) {
            entry.trace = trace;
            return true;
        }
        if traces.len() >= usize::from(TRACES_NESTED_MAX.get()) {
            return false;
        }
        traces.push(Entry { span, trace });
        true
    });
    if begun != Ok(true) {
        count_untraced();
    }
    begun == Ok(true)
}

/// Takes the calling thread out of the trace `span` brought it into, and out of those begun inside it and not ended;
/// the trace, or `None` when the thread is in none of `span`.
pub(crate) fn end(span: MarkId) -> Option<SpanTrace> {
    TRACES
        .try_with(|t| {
            let mut traces = t.borrow_mut();
            let at = traces.iter().rposition(|e| e.span == span)?;
            let trace = traces.get(at).map(|e| e.trace);
            traces.truncate(at);
            trace
        })
        .ok()
        .flatten()
}

/// The innermost trace of the calling thread.
fn top() -> Option<Entry> {
    TRACES.try_with(|t| t.borrow().last().copied()).ok().flatten()
}

/// 64 random bits: a hash of a process-wide count under keys the standard library seeds from the system.
fn random() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use exact_units::Seq;

    use super::*;
    use crate::id::ThreadId;

    fn mark(seq: u64) -> MarkId {
        MarkId {
            thread: ThreadId::new(1).unwrap(),
            seq: Seq::new(seq),
        }
    }

    #[test]
    fn span_ids_keep_the_thread_bits_and_turn_back() {
        assert_eq!(span_ids().key >> (u64::BITS - MARK_ID_THREAD_WIDTH.get()), 0);
        let id = span_id(mark(5)).unwrap();
        assert_eq!(span_ids().mark_id(id), Some(mark(5).saved()));
    }

    #[test]
    fn fresh_traces_differ() {
        let (a, b) = (fresh(), fresh());
        assert_ne!(a.trace_id, b.trace_id);
        assert!(a.flags.is_sampled());
    }

    #[test]
    fn an_end_takes_the_traces_begun_inside() {
        let (outer, inner) = (mark(1), mark(2));
        assert!(begin(outer, fresh()));
        assert!(begin(inner, fresh()));
        assert!(end(outer).is_some());
        assert_eq!(of(inner), None, "an inner trace left open ends with its outer one");
        assert!(top().is_none());
    }

    #[test]
    fn a_thread_is_in_at_most_its_max_of_traces() {
        let max = u64::from(TRACES_NESTED_MAX.get());
        for seq in 1..=max {
            assert!(begin(mark(seq), fresh()));
        }
        assert!(!begin(mark(max + 1), fresh()), "one past the max");
        assert!(begin(mark(max), fresh()), "a span sets its own trace again");
        end(mark(1));
    }
}
