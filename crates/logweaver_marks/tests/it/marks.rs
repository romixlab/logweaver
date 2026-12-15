//! Spans, instants, their arguments and causes, as a drain hands them on.

use exact_units::Nanos;
use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{ARGS_MAX, ArgKind, Callsite, Drain, Field, Filter, Level, instant, set_filter, span, suppress};

static OUTER: Callsite = Callsite::span("test.outer").at(module_path!(), file!(), line!());
static INNER: Callsite = Callsite::span("test.inner");
static HIT: Callsite = Callsite::instant("test.hit").with_fields(&[Field::new("key", ArgKind::U64)]);
static DEBUG: Callsite = Callsite::span("test.debug").with_level(Level::Debug);
static ALL: Callsite = Callsite::span("test.all").with_fields(&[
    Field::new("u", ArgKind::U64),
    Field::new("i", ArgKind::I64),
    Field::new("f", ArgKind::F64),
    Field::new("b", ArgKind::Bool),
    Field::new("s", ArgKind::Str),
    Field::new("raw", ArgKind::Bytes),
]);

/// The only mark of `sink`.
fn one(sink: &Collect) -> Option<&Kept> {
    assert_eq!(sink.marks.len(), 1, "one mark: {:?}", sink.marks);
    sink.marks.first()
}

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

#[test]
fn off_records_nothing() {
    set_filter(Filter::OFF);
    let outer = span(&OUTER);
    assert!(!outer.is_on(), "a span while marks are off is off");
    assert_eq!(outer.id(), None, "and has no id");
    drop(outer);
    instant(&HIT).u64(0, 1);
    let sink = drained();
    assert!(sink.marks.is_empty(), "nothing recorded: {:?}", sink.marks);
    assert!(sink.callsites.is_empty(), "no callsite registered");
}

#[test]
fn a_level_above_the_one_set_records_nothing() {
    set_filter(Filter::up_to(Level::Info));
    drop(span(&DEBUG));
    drop(span(&OUTER));
    let sink = drained();
    assert_eq!(sink.of_callsite(&DEBUG).count(), 0, "debug is above info");
    assert_eq!(sink.of_callsite(&OUTER).count(), 1, "info is recorded");
}

#[test]
fn spans_nest_by_depth() {
    set_filter(Filter::up_to(Level::Trace));
    {
        let _outer = span(&OUTER);
        drop(span(&INNER));
        drop(span(&INNER));
    }
    drop(span(&OUTER));
    let sink = drained();
    let got: Vec<(&str, u16)> = sink
        .marks
        .iter()
        .map(|m| (logweaver_marks::callsite(m.callsite).unwrap().name(), m.depth))
        .collect();
    let want = [
        ("test.inner", 1),
        ("test.inner", 1),
        ("test.outer", 0),
        ("test.outer", 0),
    ];
    assert_eq!(got, want, "inner spans end first, one deeper");
    let (inners, outers) = sink.marks.split_at_checked(2).unwrap();
    let outer = outers.first().unwrap();
    for inner in inners {
        assert!(
            outer.start <= inner.start && inner.end <= outer.end,
            "{inner:?} lies within {outer:?}"
        );
    }
    let seqs: Vec<u64> = sink.marks.iter().map(|m| m.id.seq.get()).collect();
    assert_eq!(seqs, [2, 3, 1, 4], "marks are numbered in the order they start");
}

#[test]
fn every_kind_of_argument_reads_back() {
    set_filter(Filter::up_to(Level::Trace));
    span(&ALL)
        .u64(0, 7)
        .i64(1, -7)
        .f64(2, 1.5)
        .bool(3, true)
        .str(4, "lane")
        .bytes(5, &[9, 8]);
    let sink = drained();
    let mark = one(&sink).unwrap();
    let want = vec![
        (0, Owned::U64(7)),
        (1, Owned::I64(-7)),
        (2, Owned::F64(1.5)),
        (3, Owned::Bool(true)),
        (4, Owned::Str("lane".to_owned())),
        (5, Owned::Bytes(vec![9, 8])),
    ];
    assert_eq!(mark.args, want, "the arguments as set");
    assert!(!mark.args_lost, "all fit");
}

#[test]
fn text_that_does_not_fit_is_cut_and_counted() {
    set_filter(Filter::up_to(Level::Trace));
    let before = logweaver_marks::counts().args_lost;
    span(&ALL).u64(0, 1).str(4, &"x".repeat(200));
    let sink = drained();
    let mark = one(&sink).unwrap();
    let kept = usize::from(ARGS_MAX.get()) - 9 - 2 - '\u{2026}'.len_utf8();
    let cut = format!("{}\u{2026}", "x".repeat(kept));
    assert_eq!(
        mark.args,
        vec![(0, Owned::U64(1)), (4, Owned::Str(cut))],
        "the text cut to the room, marked"
    );
    assert!(mark.args_lost, "the mark says one was cut");
    let lost = logweaver_marks::counts()
        .args_lost
        .get()
        .checked_sub(before.get())
        .unwrap();
    assert_eq!(lost, 1, "and the process counts it");
}

#[test]
fn warnings_one_after_another_each_keep_their_long_text() {
    set_filter(Filter::up_to(Level::Trace));
    let why = "y".repeat(200);
    // more than the heap buffers there are: each warning gives its own back as it is recorded
    for _ in 0..300 {
        logweaver_marks::warn!("it failed: {why}", why: str = why);
        let sink = drained();
        let mark = one(&sink).unwrap();
        assert_eq!(mark.args, vec![(0, Owned::Str(why.clone()))], "whole");
    }
}

#[test]
fn a_warning_keeps_text_past_the_room_of_other_marks() {
    set_filter(Filter::up_to(Level::Trace));
    let why = "y".repeat(200);
    logweaver_marks::warn!("it failed: {why}", why: str = why);
    let sink = drained();
    let mark = one(&sink).unwrap();
    assert_eq!(mark.args, vec![(0, Owned::Str(why))], "whole");
    assert!(!mark.args_lost, "nothing cut");
}

#[test]
fn an_instant_takes_its_time_at_creation() {
    set_filter(Filter::up_to(Level::Trace));
    let before = logweaver_marks::now();
    instant(&HIT).u64(0, 42);
    let sink = drained();
    let mark = one(&sink).unwrap();
    assert_eq!(mark.start, mark.end, "an instant has no duration");
    assert!(mark.start >= before, "taken after {before:?}");
    assert_eq!(mark.args, vec![(0, Owned::U64(42))], "with its argument");
    assert!(
        mark.start > Nanos::new(0) || before == Nanos::new(0),
        "on the marks' clock"
    );
}

#[test]
fn a_cause_links_marks_across_threads() {
    set_filter(Filter::up_to(Level::Trace));
    let outer = span(&OUTER);
    let cause = outer.id();
    assert!(cause.is_some(), "a recorded span has an id");
    let effect = std::thread::spawn(move || {
        let mut hit = instant(&HIT);
        hit.caused_by(cause);
        hit.id()
    })
    .join()
    .unwrap();
    drop(outer);
    let sink = drained();
    let hit = sink.of_callsite(&HIT).next().unwrap();
    assert_eq!(hit.cause, cause, "the instant names the span as its cause");
    assert_eq!(Some(hit.id), effect, "and has the id it gave out");
    assert_ne!(hit.id.thread, cause.unwrap().thread, "on another thread");
    let outer = sink.of_callsite(&OUTER).next().unwrap();
    assert_eq!(Some(outer.id), cause, "the cause is the span recorded");
}

#[test]
fn suppress_keeps_a_thread_quiet_until_dropped() {
    set_filter(Filter::up_to(Level::Trace));
    {
        let _quiet = suppress();
        let nested = suppress();
        drop(nested);
        assert!(!span(&OUTER).is_on(), "suppressed while an outer guard is held");
    }
    drop(span(&INNER));
    let sink = drained();
    assert_eq!(sink.of_callsite(&OUTER).count(), 0, "nothing while suppressed");
    assert_eq!(sink.of_callsite(&INNER).count(), 1, "recorded once the guard dropped");
}
