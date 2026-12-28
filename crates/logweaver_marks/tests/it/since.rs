//! Stretches recorded once, at their end: in place among their thread's spans, or refused and counted.

use std::cell::Cell;

use exact_units::Nanos;
use logweaver_marks::fakes::{Collect, Owned};
use logweaver_marks::{
    ArgKind, Boost, Callsite, Drain, Field, Filter, Level, counts, instant, now, set_filter, since, span, suppress,
};
use logweaver_testkit::alloc::allocations;

static OUTER: Callsite = Callsite::span("test.outer");
static WAIT: Callsite = Callsite::span("test.wait")
    .with_level(Level::Debug)
    .with_fields(&[Field::new("lock", ArgKind::Str)]);
static AFTER: Callsite = Callsite::span("test.after");
static HIT: Callsite = Callsite::instant("test.hit");

fn on() {
    set_filter(Filter::up_to(Level::Trace));
}

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The marks of `callsite` in `sink`, and the stretches refused so far.
fn waits(sink: &Collect) -> (usize, u64) {
    (sink.of_callsite(&WAIT).count(), counts().overlapped.get())
}

#[test]
fn a_stretch_is_a_span_from_its_start_to_its_end() {
    on();
    {
        let _outer = span(&OUTER);
        let before = now();
        let wait = since(&WAIT);
        let begun = now();
        let blocked = now();
        wait.end(|wait| {
            wait.str(0, "runs");
        });
        let after = now();
        drop(span(&AFTER));
        let sink = drained();
        let wait = sink.of_callsite(&WAIT).next().unwrap();
        assert!(before <= wait.start && wait.start <= begun, "starts where it was taken");
        assert!(blocked <= wait.end && wait.end <= after, "ends where it was recorded");
        assert_eq!(wait.depth, 1, "nested in the span around it");
        assert_eq!(wait.args, [(0, Owned::Str("runs".to_owned()))], "with its argument");
        let next = sink.of_callsite(&AFTER).next().unwrap();
        assert_eq!(next.depth, 1, "the thread is back at its depth");
        assert!(wait.end <= next.start, "and its spans stay in order");
        assert!(
            wait.id.seq.get() < next.id.seq.get(),
            "numbered in the order they start"
        );
    }
    assert_eq!(counts().overlapped.get(), 0, "nothing refused");
}

#[test]
fn a_dropped_or_short_stretch_records_nothing() {
    on();
    drop(since(&WAIT));
    let set = Cell::new(false);
    since(&WAIT).end_past(Nanos::new(u64::MAX), |_| set.set(true));
    assert!(!set.get(), "no argument computed");
    assert_eq!(waits(&drained()), (0, 0), "nothing recorded, nothing counted");
    since(&WAIT).end_past(Nanos::new(0), |_| set.set(true));
    assert!(set.get(), "one long enough is set");
    assert_eq!(waits(&drained()), (1, 0), "and recorded");
}

#[test]
fn a_stretch_with_a_mark_inside_is_refused_and_counted() {
    on();
    let set = Cell::new(false);
    let wait = since(&WAIT);
    drop(span(&AFTER));
    wait.end(|_| set.set(true));
    assert_eq!(waits(&drained()), (0, 1), "a span inside it");
    let wait = since(&WAIT);
    instant(&HIT);
    wait.end(|_| set.set(true));
    assert_eq!(waits(&drained()), (0, 2), "an instant inside it");
    let wait = since(&WAIT);
    let open = span(&AFTER);
    wait.end(|_| set.set(true));
    drop(open);
    let sink = drained();
    assert_eq!(waits(&sink), (0, 3), "a span opened inside it");
    assert_eq!(sink.of_callsite(&AFTER).count(), 1, "which is recorded");
    assert!(!set.get(), "no argument computed");
}

#[test]
fn a_stretch_that_outlives_the_span_around_it_is_refused_and_counted() {
    on();
    let outer = span(&OUTER);
    let wait = since(&WAIT);
    drop(outer);
    wait.end(|_| ());
    let sink = drained();
    assert_eq!(waits(&sink), (0, 1), "it would overlap the span");
    assert_eq!(sink.of_callsite(&OUTER).count(), 1, "which is recorded");
}

#[test]
fn of_two_stretches_at_once_the_first_to_end_is_recorded() {
    on();
    let first = since(&WAIT);
    let second = since(&WAIT);
    second.end(|_| ());
    first.end(|_| ());
    assert_eq!(waits(&drained()), (1, 1), "the other is refused");
}

#[test]
fn off_or_suppressed_takes_no_start() {
    set_filter(Filter::OFF);
    let wait = since(&WAIT);
    assert!(!wait.is_on(), "off");
    on();
    wait.end(|_| ());
    assert_eq!(waits(&drained()), (0, 0), "marks turned on since know no start");
    {
        let _quiet = suppress();
        assert!(!since(&WAIT).is_on(), "suppressed");
    }
    let wait = since(&WAIT);
    set_filter(Filter::OFF);
    wait.end(|_| ());
    on();
    assert_eq!(waits(&drained()), (0, 0), "marks turned off since record nothing");
}

#[test]
fn a_boost_inside_spans_selects_a_stretch_in_them_alone() {
    set_filter(Filter::up_to(Level::Info));
    let raise = "debug".parse().unwrap();
    logweaver_marks::boost(Boost::in_spans("test.outer", raise, exact_units::Millis::new(60_000))).unwrap();
    since(&WAIT).end(|_| ());
    assert_eq!(waits(&drained()), (0, 0), "outside the span");
    {
        let _outer = span(&OUTER);
        since(&WAIT).end(|_| ());
    }
    assert_eq!(waits(&drained()), (1, 0), "inside it");
}

#[test]
fn a_thread_that_only_waited_is_registered_before_its_start() {
    on();
    let ended = std::thread::spawn(|| drop(span(&AFTER)));
    ended.join().unwrap();
    std::thread::spawn(|| since(&WAIT).end(|_| ())).join().unwrap();
    let sink = drained();
    let after = sink.of_callsite(&AFTER).next().unwrap();
    let wait = sink.of_callsite(&WAIT).next().unwrap();
    assert!(after.id.thread < wait.id.thread, "numbered after the thread before it");
    assert!(after.end <= wait.start, "and starts after that one ended");
}

#[test]
fn warm_stretches_allocate_nothing() {
    on();
    let wait = |_: u32| {
        since(&WAIT).end(|wait| {
            wait.str(0, "runs");
        });
    };
    wait(0);
    let before = allocations();
    (1..=100).for_each(wait);
    assert_eq!(allocations(), before, "100 warm stretches allocated nothing");
}
