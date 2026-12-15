//! Async spans: guards that cross threads and `.await`, and futures that carry one.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use pin_project_lite::pin_project;

use crate::callsite::{Callsite, MarkKind};
use crate::clock::now;
use crate::counts::{count_dropped, count_unlisted};
use crate::id::MarkId;
use crate::mark::FieldValue;
use crate::mark::{EndSpan, Sealed};
use crate::mark::{Marker, Nest, Open, enabled};
use crate::open::{Held, OpenSpan};
use crate::record::{AsyncEnd, EndedAsync};
use crate::sync::lock;
use crate::thread::{self, ThreadBuf};
use crate::trace::{self, TraceContext};

/// An async span: a stretch of work that belongs to no thread, from [`async_span`](fn@async_span) until
/// [`AsyncSpan::end`].
///
/// The guard is `Send`: it may be held over `.await`, moved to another thread and ended there. It nests in no span
/// and no span nests in it, so a reader shows it on a lane of its own. A guard dropped without an end is recorded
/// too, as [`AsyncEnd::Dropped`]: its future was cancelled, or the code returned early or panicked.
///
/// The guard is a few words wide, so a future that holds it stays small.
#[derive(Debug)]
#[must_use = "an async span dropped without an end is recorded as dropped"]
pub struct AsyncSpan {
    callsite: &'static Callsite,
    /// The span, while it is recorded and has not ended.
    on: Option<On>,
}

/// A recorded span and the thread that opened it.
///
/// Only pointers, so a guard that is off is one null word to set and to check.
#[derive(Debug)]
struct On {
    /// Boxed, as the guard moves; the box is one of the opening thread's table, which takes it back.
    held: Box<Held>,
    buf: Arc<ThreadBuf>,
}

/// Opens an async span of `callsite`; it ends at [`AsyncSpan::end`] or when the guard drops.
///
/// While the filter does not select `callsite` this costs one relaxed load and a comparison, and the guard does
/// nothing.
///
/// # Panics
///
/// When `callsite` is an instant's callsite, in debug builds.
#[inline]
pub fn async_span(callsite: &'static Callsite) -> AsyncSpan {
    async_span_with(callsite, |_| ())
}

/// Opens an async span of `callsite` and sets its arguments and cause with `set`, called only while the span is
/// recorded.
///
/// What `async_span!` expands to.
///
/// ```
/// use logweaver_marks::{ArgKind, Callsite, Field, kind};
///
/// static CALL: Callsite = Callsite::span("mcp.call")
///     .with_fields(&[Field::new("tool", ArgKind::Str), Field::new("outcome", ArgKind::Str)]);
///
/// let mut call = logweaver_marks::async_span_with(&CALL, |call| {
///     call.str(0, "deploy");
/// });
/// std::thread::spawn(move || {
///     call.field::<kind::Str, _>("outcome", "approved");
///     call.end();
/// });
/// ```
///
/// # Panics
///
/// When `callsite` is an instant's callsite, in debug builds.
#[inline]
pub fn async_span_with(callsite: &'static Callsite, set: impl FnOnce(&mut Marker)) -> AsyncSpan {
    debug_assert!(
        callsite.kind() == MarkKind::Span,
        "async_span() takes a span's callsite"
    );
    AsyncSpan {
        callsite,
        on: if enabled(callsite) { open(callsite, set) } else { None },
    }
}

/// Opens an async span while marks of `callsite` are on: out of line, so one that is off stays a load and a branch.
#[inline(never)]
fn open(callsite: &'static Callsite, set: impl FnOnce(&mut Marker)) -> Option<On> {
    let mut open = Open::new(callsite, Nest::Async)?;
    let Some(buf) = thread::current() else {
        // Its thread is ending and has no number left to name the span by.
        count_dropped();
        return None;
    };
    open.opener = Some(buf.id);
    let mut marker = Marker { open: Some(open) };
    set(&mut marker);
    // A trace set on it moves from the thread into the guard; else it takes the thread's.
    let trace = marker.open.as_mut().and_then(|open| {
        if open.traced {
            open.traced = false;
            open.mark_id().and_then(trace::end)
        } else {
            trace::current().map(trace::continuing)
        }
    });
    let listing = marker.open.as_ref().map(|open| OpenSpan {
        callsite: open.id(),
        start: open.start,
        id: MarkId {
            thread: buf.id,
            seq: open.seq,
        },
        cause: open.cause,
        trace,
        args: open.args.listed(),
    });
    let (slot, spare) = {
        let mut table = lock(&buf.open);
        (listing.and_then(|span| table.add(span)), table.spare())
    };
    if slot.is_none() {
        count_unlisted();
    }
    let held = Held { marker, slot, trace };
    let held = match spare {
        Some(mut spare) => {
            *spare = held;
            spare
        }
        None => Box::new(held),
    };
    Some(On { held, buf })
}

impl AsyncSpan {
    /// Its id, to name it as the cause of other marks; `None` while it is not recorded.
    pub fn id(&self) -> Option<MarkId> {
        self.on.as_ref()?.held.marker.id()
    }

    /// Whether the span will be recorded.
    #[inline]
    pub const fn is_on(&self) -> bool {
        self.on.is_some()
    }

    /// Continues the trace of `parent`, a context another process or thread handed on, as
    /// [`Marker::trace_parent`] does; it replaces the trace of the thread that opened the span.
    pub fn trace_parent(&mut self, parent: Option<&TraceContext>) -> &mut Self {
        if let (Some(on), Some(parent)) = (&mut self.on, parent.filter(|p| p.is_valid())) {
            on.held.trace = Some(trace::continuing(*parent));
        }
        self
    }

    /// Starts a new trace at the span, as [`Marker::new_trace`] does.
    pub fn new_trace(&mut self) -> &mut Self {
        if let Some(on) = &mut self.on {
            on.held.trace = Some(trace::fresh());
        }
        self
    }

    /// The context the span hands on to the work it calls, as [`Marker::context`] gives it.
    ///
    /// An async span takes the trace of the thread that opened it; one opened in no trace starts one here. While
    /// the span is not recorded it is [`trace::current`].
    pub fn context(&mut self) -> Option<TraceContext> {
        let Some(on) = &mut self.on else {
            return trace::current();
        };
        let id = on.held.marker.id()?;
        let trace = on.held.trace.get_or_insert_with(trace::fresh);
        Some(trace.context(trace::span_id(id)?))
    }

    /// Sets the field named `name` of its callsite to `value`, which fits kind `K`: the outcome, before the end.
    ///
    /// [`Marker::field`] on the span: it does nothing while the span is not recorded.
    ///
    /// # Panics
    ///
    /// When the callsite declares no field `name`, or declares it with another kind than the value's, in debug
    /// builds.
    pub fn field<K, V: FieldValue<K> + ?Sized>(&mut self, name: &str, value: &V) {
        if let Some(on) = &mut self.on {
            on.held.marker.field(name, value);
        }
    }

    /// Ends the span now and records it, on whichever thread this is.
    #[inline]
    pub fn end(mut self) {
        self.close(AsyncEnd::Ended);
    }

    /// Ends and records the span as `end`, unless it is not recorded or was ended.
    #[inline]
    fn close(&mut self, end: AsyncEnd) {
        if let Some(on) = self.on.take() {
            on.record(end);
        }
    }

    /// Runs `future` in the span, which ends when the future is ready.
    ///
    /// The future may move between threads from one poll to the next. A future dropped before it is ready leaves the
    /// span [`AsyncEnd::Dropped`]. A boost inside spans of this name ([`crate::Boost::in_spans`]) raises the marks made while the
    /// future is polled, on the thread that polls it.
    ///
    /// ```
    /// # async fn answer() {}
    /// # async fn call() {
    /// logweaver_marks::async_span!("mcp.call", tool = "deploy").in_future(answer()).await;
    /// # }
    /// ```
    pub fn in_future<F: Future>(self, future: F) -> impl Future<Output = F::Output> {
        self.in_future_with(future, |span, _| span.end())
    }

    /// Runs `future` in the span as [`AsyncSpan::in_future`] does; `end` is given the span and the output to end it
    /// with its outcome.
    ///
    /// ```
    /// # async fn answer() -> Result<(), String> { Ok(()) }
    /// # async fn call() {
    /// let answered = logweaver_marks::async_span!("mcp.call", tool = "deploy", ok: bool = _)
    ///     .in_future_with(answer(), |call, answer| logweaver_marks::end_span!(call, ok = answer.is_ok()))
    ///     .await;
    /// # }
    /// ```
    pub fn in_future_with<F: Future, E: FnOnce(Self, &F::Output)>(
        self,
        future: F,
        end: E,
    ) -> impl Future<Output = F::Output> {
        InFuture {
            future,
            open: Some((self, end)),
        }
    }
}

impl On {
    /// Takes the span off its thread's list, then appends its record to this thread's buffer: a writer that lists
    /// the open spans after its last drain sees each span once.
    #[inline(never)]
    fn record(self, how: AsyncEnd) {
        let end = now();
        let Self { mut held, buf } = self;
        let open = held.marker.open.take();
        let trace = held.trace.take();
        lock(&buf.open).remove(held);
        // Borrowed: a move would copy the span's arguments a second time.
        if let Some(open) = &open {
            let asynchronous = EndedAsync {
                opener: buf.id,
                end: how,
            };
            match &trace {
                Some(trace) => open.record_traced(end, Some(asynchronous), trace),
                None => open.record_async(end, asynchronous),
            }
        }
    }
}

impl Sealed for AsyncSpan {}

impl EndSpan for AsyncSpan {
    #[inline]
    fn is_on(&self) -> bool {
        Self::is_on(self)
    }

    #[inline]
    fn field<K, V: FieldValue<K> + ?Sized>(&mut self, name: &str, value: &V) {
        Self::field(self, name, value);
    }

    #[inline]
    fn end(self) {
        Self::end(self);
    }
}

impl Drop for AsyncSpan {
    #[inline]
    fn drop(&mut self) {
        self.close(AsyncEnd::Dropped);
    }
}

pin_project! {
    /// A future and the span it runs in, until it is ready.
    struct InFuture<F, E> {
        #[pin]
        future: F,
        // After the future: what it holds is dropped inside the span
        open: Option<(AsyncSpan, E)>,
    }
}

impl<F: Future, E: FnOnce(AsyncSpan, &F::Output)> Future for InFuture<F, E> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        let this = self.project();
        let inside = this.open.as_ref().and_then(|(span, _)| Inside::enter(span));
        let polled = this.future.poll(cx);
        drop(inside);
        if let Poll::Ready(output) = &polled
            && let Some((span, end)) = this.open.take()
        {
            end(span, output);
        }
        polled
    }
}

/// While held, the calling thread is inside the boosts a span opens and in the trace it names.
struct Inside {
    boosts: Option<thread::Entered>,
    /// The span, when the thread is in its trace.
    traced: Option<MarkId>,
}

impl Inside {
    /// Enters the boosts inside spans of `span`'s name and the span's trace, if the span is recorded and has either.
    fn enter(span: &AsyncSpan) -> Option<Self> {
        let on = span.on.as_ref()?;
        let (_, opens) = span.callsite.boost_slots();
        let boosts = (opens != 0).then(|| thread::enter_boosts(opens));
        let traced = on.held.trace.and_then(|trace| {
            let id = on.held.marker.id()?;
            trace::begin(id, trace).then_some(id)
        });
        (boosts.is_some() || traced.is_some()).then_some(Self { boosts, traced })
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        if let Some(boosts) = self.boosts {
            thread::leave_boosts(boosts);
        }
        if let Some(id) = self.traced {
            trace::end(id);
        }
    }
}
