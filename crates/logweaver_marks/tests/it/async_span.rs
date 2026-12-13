//! Async spans: guards moved across threads and `.await`, fields at the end, spans dropped and spans still open.

use std::future::Future;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};
use std::thread;

use exact_units::Millis;
use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{
    AsyncEnd, AsyncSpan, Boost, Callsite, Drain, Filter, Level, OPEN_SPANS_MAX, OpenSpan, async_span, boost, counts,
    end_span, event, instant, open_spans, set_filter, span,
};
use logweaver_testkit::alloc::allocations;
use tokio::sync::oneshot;

static CALL: Callsite = Callsite::span("test.call");
static WORK: Callsite = Callsite::span("test.work");
static DETAIL: Callsite =
    Callsite::instant("test.detail")
        .with_level(Level::Debug)
        .at("test::detail", file!(), line!());

fn on() {
    set_filter(Filter::up_to(Level::Trace));
}

fn drained(drain: &mut Drain) -> Collect {
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    sink
}

/// The only async span of `sink`.
#[expect(clippy::unwrap_used, reason = "a test helper: a missing span fails the test")]
fn one(sink: &Collect) -> &Kept {
    let spans: Vec<&Kept> = sink.marks.iter().filter(|m| m.async_end.is_some()).collect();
    assert_eq!(spans.len(), 1, "one async span: {:?}", sink.marks);
    spans.first().unwrap()
}

fn listed() -> Vec<OpenSpan> {
    let mut open = Vec::new();
    open_spans(&mut open);
    open
}

fn text(value: &str) -> Owned {
    Owned::Str(value.to_owned())
}

/// Polls `future` once on a thread of its own.
#[expect(clippy::unwrap_used, reason = "a test helper: a poll that panics fails the test")]
fn poll_elsewhere<F: Future<Output: Send> + Send>(future: Pin<&mut F>) -> Poll<F::Output> {
    thread::scope(|s| {
        s.spawn(|| future.poll(&mut Context::from_waker(Waker::noop())))
            .join()
            .unwrap()
    })
}

/// Pending at the first polls, as often as it says, marking a detail at each.
struct After(u8);

impl Future for After {
    type Output = u8;

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u8> {
        instant(&DETAIL);
        match self.0.checked_sub(1) {
            None => Poll::Ready(7),
            Some(left) => {
                self.0 = left;
                Poll::Pending
            }
        }
    }
}

#[test]
fn a_span_ends_on_another_thread_under_the_id_it_was_opened_with() {
    on();
    let outer = span(&WORK);
    let call = async_span!("test.call", tool = "deploy", outcome: str = _, bytes: u64 = _);
    let opened = call.id().unwrap();
    drop(span(&WORK));
    let ended_on = thread::spawn(move || {
        assert_eq!(call.id(), Some(opened), "its id moves with it");
        let on = span(&WORK).id().unwrap().thread;
        end_span!(call, outcome = "approved", bytes: u64 = 4096);
        on
    })
    .join()
    .unwrap();
    drop(outer);
    let sink = drained(&mut Drain::new());
    let call = one(&sink);
    assert_eq!(
        (call.id, call.depth),
        (opened, 0),
        "the opener's mark, nested in nothing"
    );
    assert_ne!(call.id.thread, ended_on, "though its record was made on another thread");
    assert_eq!(call.async_end, Some(AsyncEnd::Ended), "it was ended");
    assert!(call.start < call.end, "a duration over both threads");
    assert_eq!(
        call.args,
        [(0, text("deploy")), (1, text("approved")), (2, Owned::U64(4096))],
        "the fields of the start, then those of the end at their places"
    );
    let depths: Vec<u16> = sink
        .of(opened.thread)
        .filter(|m| m.async_end.is_none())
        .map(|m| m.depth)
        .collect();
    assert_eq!(depths, [1, 0], "the thread's own spans nest as if it were not there");
    assert!(sink.marks.iter().all(|m| !m.args_lost), "no argument lost");
}

#[test]
fn a_span_is_held_over_await_on_a_runtime_of_several_threads() {
    on();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    let (answer, answered) = oneshot::channel::<&str>();
    let (asked, waits) = oneshot::channel::<()>();
    let call = runtime.spawn(async move {
        let call = async_span!("test.call", outcome: str = _);
        asked.send(()).unwrap();
        let outcome = answered.await.unwrap();
        end_span!(call, outcome);
    });
    runtime.block_on(waits).unwrap();
    assert_eq!(listed().len(), 1, "open while it waits");
    answer.send("approved").unwrap();
    runtime.block_on(call).unwrap();
    assert!(listed().is_empty(), "and not once it ended");
    let sink = drained(&mut Drain::new());
    assert_eq!(one(&sink).args, [(0, text("approved"))], "the outcome");
}

#[test]
fn a_future_carries_its_span_from_thread_to_thread() {
    on();
    let call = async_span!("test.call", answer: u64 = _)
        .in_future_with(After(1), |call, answer| end_span!(call, answer = *answer));
    let mut call = pin!(call);
    assert_eq!(poll_elsewhere(call.as_mut()), Poll::Pending, "not ready yet");
    assert_eq!(listed().len(), 1, "open between its polls");
    assert_eq!(poll_elsewhere(call.as_mut()), Poll::Ready(7), "the future's output");
    let sink = drained(&mut Drain::new());
    let call = one(&sink);
    assert_eq!(call.async_end, Some(AsyncEnd::Ended), "ended when the future was ready");
    assert_eq!(call.args, [(0, Owned::U64(7))], "with a field taken from its output");
}

#[test]
fn a_span_dropped_without_an_end_says_so() {
    on();
    let mut drain = Drain::new();
    let mut call = Box::pin(async_span!("test.call", tool = "deploy", outcome: str = _).in_future(After(9)));
    assert_eq!(poll_elsewhere(call.as_mut()), Poll::Pending, "not ready yet");
    drop(call);
    let sink = drained(&mut drain);
    let cancelled = one(&sink);
    assert_eq!(cancelled.async_end, Some(AsyncEnd::Dropped), "its future was cancelled");
    assert_eq!(cancelled.args, [(0, text("deploy"))], "with what it was opened with");

    let panicked = thread::spawn(|| {
        let _call = async_span(&CALL);
        std::panic::resume_unwind(Box::new("the work failed"));
    })
    .join();
    assert!(panicked.is_err(), "the thread panicked");
    assert_eq!(
        one(&drained(&mut drain)).async_end,
        Some(AsyncEnd::Dropped),
        "and dropped it"
    );
    assert!(listed().is_empty(), "neither is open");
}

#[test]
fn an_open_span_is_listed_after_its_thread_ended() {
    on();
    let mut drain = Drain::new();
    let cause = span(&WORK).id();
    let call = thread::spawn(move || {
        logweaver_marks::async_span_with(&CALL, |call| {
            call.caused_by(cause);
        })
    })
    .join()
    .unwrap();
    assert!(
        drained(&mut drain).marks.iter().all(|m| m.async_end.is_none()),
        "no record of it yet"
    );
    drained(&mut drain);
    assert_eq!(drain.threads(), 2, "its thread stays while the span is open");
    let open = listed();
    let first = open.first().unwrap();
    assert_eq!((open.len(), Some(first.id)), (1, call.id()), "the one open span");
    assert_eq!(first.cause, cause, "with its cause");
    call.end();
    assert!(listed().is_empty(), "off the list at its end");
    let ended = drained(&mut drain);
    assert_eq!(
        (one(&ended).start, one(&ended).id),
        (first.start, first.id),
        "the same span"
    );
    drained(&mut drain);
    assert_eq!(drain.threads(), 1, "then its thread is let go");
}

#[test]
fn spans_past_the_listed_ones_are_counted_and_recorded() {
    on();
    let spans: Vec<AsyncSpan> = (0..=OPEN_SPANS_MAX).map(|_| async_span(&CALL)).collect();
    assert_eq!(listed().len(), usize::from(OPEN_SPANS_MAX), "the most that are listed");
    assert_eq!(counts().unlisted.get(), 1, "one more is counted");
    let opened = spans.len();
    spans.into_iter().for_each(AsyncSpan::end);
    assert_eq!(drained(&mut Drain::new()).marks.len(), opened, "every one is recorded");
}

#[test]
fn off_records_lists_and_computes_nothing() {
    set_filter(Filter::OFF);
    let computed = std::cell::Cell::new(false);
    let compute = || {
        computed.set(true);
        7_u64
    };
    let call = async_span!("test.call", n = compute(), answer: u64 = _);
    assert!(!call.is_on() && call.id().is_none(), "off, it has no id");
    assert!(listed().is_empty(), "and is not listed");
    end_span!(call, answer = compute());
    let future = async_span!("test.call").in_future(After(0));
    assert_eq!(
        poll_elsewhere(pin!(future)),
        Poll::Ready(7),
        "its future runs all the same"
    );
    assert!(!computed.get(), "no value was computed");
    let sink = drained(&mut Drain::new());
    assert!(sink.marks.is_empty() && sink.callsites.is_empty(), "nothing recorded");
}

#[test]
fn a_filter_set_off_meanwhile_lets_an_open_span_end() {
    on();
    let call = async_span(&CALL);
    set_filter(Filter::OFF);
    call.end();
    assert_eq!(
        one(&drained(&mut Drain::new())).async_end,
        Some(AsyncEnd::Ended),
        "recorded as any span"
    );
}

/// A boost inside spans records the span itself, and raises what its future marks on the threads that poll it, not
/// what their threads mark beside it.
#[test]
fn a_boost_inside_spans_follows_the_future() {
    set_filter("off".parse().unwrap());
    let lasting = Millis::new(10 * 60 * 1000);
    boost(Boost::in_spans(
        "test.call",
        "test::detail=debug".parse().unwrap(),
        lasting,
    ))
    .unwrap();
    let call = async_span(&CALL);
    instant(&DETAIL);
    let mut call = pin!(call.in_future(After(1)));
    assert_eq!(poll_elsewhere(call.as_mut()), Poll::Pending, "the first poll");
    instant(&DETAIL);
    assert_eq!(
        call.as_mut().poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(7),
        "the second"
    );
    instant(&DETAIL);
    let sink = drained(&mut Drain::new());
    assert_eq!(one(&sink).async_end, Some(AsyncEnd::Ended), "the span itself");
    assert_eq!(
        sink.of_callsite(&DETAIL).count(),
        2,
        "one detail per poll, none beside them"
    );
}

#[test]
fn a_warm_async_span_allocates_nothing() {
    on();
    let call = |n: u64| {
        let call = async_span!("test.call", n, outcome: str = _);
        end_span!(call, outcome = "approved");
    };
    call(0);
    let before = allocations();
    (1..=100).for_each(call);
    assert_eq!(allocations(), before, "100 warm async spans allocated nothing");
    event!("test.after");
}

#[cfg(debug_assertions)]
mod refused {
    use super::{async_span, end_span, on};

    #[test]
    #[should_panic(expected = "declares no field `outcom`")]
    fn a_field_the_span_does_not_declare() {
        on();
        end_span!(async_span!("test.call", outcome: str = _), outcom = "approved");
    }

    #[test]
    #[should_panic(expected = "field `bytes` of async span test.call is declared U64")]
    fn a_value_of_another_kind() {
        on();
        end_span!(async_span!("test.call", bytes: u64 = _), bytes = 7);
    }
}
