//! Trace ids: spans that start or continue a trace record it, the spans nested in them record nothing more, and the
//! context they hand on names them.

use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::thread;

use logweaver_marks::fakes::{Collect, Kept};
use logweaver_marks::trace::{self, SpanId, TraceContext, TraceFlags, TraceId};
use logweaver_marks::{Callsite, Drain, Filter, Level, async_span, counts, instant, set_filter, span};

static REQUEST: Callsite = Callsite::span("test.request");
static WORK: Callsite = Callsite::span("test.work");
static SENT: Callsite = Callsite::instant("test.sent");
static QUIET: Callsite = Callsite::span("test.quiet").with_level(Level::Trace);

const REMOTE: TraceContext = TraceContext {
    trace_id: TraceId([0x4b; 16]),
    parent_id: SpanId([0x0f; 8]),
    flags: TraceFlags::SAMPLED,
};

fn on() {
    set_filter(Filter::up_to(Level::Debug));
}

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

#[expect(clippy::unwrap_used, reason = "a test helper: a missing mark fails the test")]
fn of<'a>(sink: &'a Collect, callsite: &Callsite) -> Vec<&'a Kept> {
    let id = sink
        .callsites
        .iter()
        .find(|(_, c)| c.name() == callsite.name())
        .unwrap()
        .0;
    sink.marks.iter().filter(|m| m.callsite == id).collect()
}

/// The only mark of `callsite`.
#[expect(clippy::unwrap_used, reason = "a test helper: a missing mark fails the test")]
fn one<'a>(sink: &'a Collect, callsite: &Callsite) -> &'a Kept {
    let marks = of(sink, callsite);
    assert_eq!(marks.len(), 1, "one {}: {marks:?}", callsite.name());
    marks.first().unwrap()
}

#[test]
fn a_span_continues_a_remote_trace_and_its_nested_spans_record_none() {
    on();
    let mut request = span(&REQUEST);
    request.trace_parent(Some(&REMOTE));
    let request_id = request.id().unwrap();
    let inside = trace::current().unwrap();
    assert_eq!(inside.trace_id, REMOTE.trace_id, "the thread is in the remote trace");
    assert_eq!(
        Some(inside.parent_id),
        trace::span_id(request_id),
        "named by the span that continued it"
    );
    drop(span(&WORK));
    drop(request);
    assert_eq!(trace::current(), None, "out of the trace once the span ends");

    let sink = drained();
    let request = one(&sink, &REQUEST);
    let trace = request.trace.unwrap();
    assert_eq!(
        (trace.trace_id, trace.parent),
        (REMOTE.trace_id, Some(REMOTE.parent_id)),
        "the remote parent"
    );
    let work = one(&sink, &WORK);
    assert_eq!(
        (work.trace, work.depth),
        (None, 1),
        "placed by its depth, not by a trace of its own"
    );
}

#[test]
fn a_nested_span_that_hands_on_its_context_names_itself_and_the_span_around_it() {
    on();
    let mut request = span(&REQUEST);
    request.new_trace();
    let request_id = request.id().unwrap();
    let mut call = span(&WORK);
    let call_id = call.id().unwrap();
    let handed = call.context().unwrap();
    assert_eq!(
        Some(handed.parent_id),
        trace::span_id(call_id),
        "the callee's parent is the call"
    );
    assert_eq!(call.context(), Some(handed), "the same context again");
    drop(call);
    let after = trace::current().unwrap();
    assert_eq!(after.trace_id, handed.trace_id, "one trace");
    assert_eq!(
        Some(after.parent_id),
        trace::span_id(request_id),
        "back in the request's trace"
    );
    drop(request);

    let sink = drained();
    let request = one(&sink, &REQUEST);
    let call = one(&sink, &WORK);
    let started = request.trace.unwrap();
    assert_eq!(
        (started.trace_id, started.parent),
        (handed.trace_id, None),
        "it starts the trace"
    );
    assert!(started.flags.is_sampled(), "a recorded trace is sampled");
    assert_eq!(
        call.trace.unwrap().parent,
        trace::span_id(request_id),
        "the call continues it from the request"
    );
}

#[test]
fn a_span_outside_any_trace_starts_one_to_hand_on() {
    on();
    let mut call = span(&WORK);
    let handed = call.context().unwrap();
    drop(call);
    let sink = drained();
    let call = one(&sink, &WORK);
    assert_eq!(
        call.trace.map(|t| (t.trace_id, t.parent)),
        Some((handed.trace_id, None))
    );
}

#[test]
fn a_span_that_is_off_hands_on_the_trace_around_it() {
    on();
    let mut quiet = span(&QUIET);
    assert!(!quiet.is_on());
    assert_eq!(quiet.context(), None, "no trace around it");
    let mut request = span(&REQUEST);
    request.trace_parent(Some(&REMOTE));
    let mut quiet = span(&QUIET);
    quiet.trace_parent(Some(&REMOTE));
    assert_eq!(quiet.context(), trace::current(), "the request's");
    drop(quiet);
    drop(request);
}

#[test]
fn an_instant_takes_a_trace_parent_of_a_queue_message() {
    on();
    instant(&SENT).trace_parent(Some(&REMOTE));
    assert_eq!(
        trace::current(),
        None,
        "an instant leaves its thread out of the trace at once"
    );
    let sink = drained();
    let sent = one(&sink, &SENT);
    assert_eq!(sent.trace.map(|t| t.parent), Some(Some(REMOTE.parent_id)));
}

#[test]
fn an_async_span_takes_its_openers_trace_and_lends_it_to_its_polls() {
    on();
    let mut request = span(&REQUEST);
    request.trace_parent(Some(&REMOTE));
    let request_id = request.id().unwrap();
    let mut call = async_span!("test.call");
    let call_id = call.id().unwrap();
    let handed = call.context().unwrap();
    assert_eq!(handed.trace_id, REMOTE.trace_id);
    let polled = thread::spawn(move || {
        let mut inside = pin!(call.in_future(async { trace::current() }));
        let current = inside.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        (current, trace::current())
    })
    .join()
    .unwrap();
    assert_eq!(
        polled.0,
        Poll::Ready(Some(handed)),
        "a poll is in the async span's trace"
    );
    assert_eq!(polled.1, None, "and the polling thread leaves it after");
    drop(request);

    let sink = drained();
    let calls: Vec<&Kept> = sink.marks.iter().filter(|m| m.async_end.is_some()).collect();
    assert_eq!(calls.len(), 1, "one async span");
    let call = calls.first().unwrap();
    assert_eq!(call.id, call_id);
    let trace = call.trace.unwrap();
    assert_eq!(
        (trace.trace_id, trace.parent),
        (REMOTE.trace_id, trace::span_id(request_id)),
        "continued from the span that opened it"
    );
}

#[test]
fn an_async_span_sets_a_trace_on_open() {
    on();
    let call = logweaver_marks::async_span_with(&REQUEST, |call| {
        call.trace_parent(Some(&REMOTE));
    });
    assert_eq!(trace::current(), None, "the trace moved into the guard");
    call.end();
    let sink = drained();
    let call = one(&sink, &REQUEST);
    assert_eq!(call.trace.map(|t| t.parent), Some(Some(REMOTE.parent_id)));
}

#[test]
fn spans_past_the_max_of_traces_record_none_and_are_counted() {
    on();
    let max = usize::from(trace::TRACES_NESTED_MAX.get());
    let mut open = Vec::new();
    for _ in 0..=max {
        let mut work = span(&WORK);
        work.new_trace();
        open.push(work);
    }
    assert_eq!(counts().untraced.get(), 1, "one past the max");
    while let Some(work) = open.pop() {
        drop(work);
    }
    let sink = drained();
    let traced = of(&sink, &WORK).iter().filter(|w| w.trace.is_some()).count();
    assert_eq!(traced, max);
}
