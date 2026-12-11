//! Spans on one thread: nesting, values, levels, callsites and the current span.

use logweaver_marks::fakes::Owned;
use logweaver_marks::{ArgKind, MarkKind};
use logweaver_marks::{Filter, Level, set_filter};

use crate::{arg, drained, install, name, named};

#[test]
fn off_records_nothing_and_registers_no_callsite() {
    install();
    set_filter(Filter::OFF);
    let span = tracing::info_span!("off.span");
    assert!(span.is_disabled(), "a span while off is disabled");
    span.in_scope(|| tracing::info!("off.event"));
    let sink = drained();
    assert!(sink.marks.is_empty(), "nothing recorded: {:?}", sink.marks);
    assert!(sink.callsites.is_empty(), "no callsite handed");
}

#[test]
fn set_filter_turns_cached_callsites_on_and_off() {
    install();
    set_filter(Filter::OFF);
    let make = || drop(tracing::debug_span!("toggled").entered());
    make();
    set_filter(Filter::up_to(Level::Debug));
    make();
    set_filter(Filter::up_to(Level::Info));
    make();
    set_filter(Filter::up_to(Level::Trace));
    make();
    let sink = drained();
    assert_eq!(
        named(&sink, "toggled").len(),
        2,
        "recorded at debug and trace, not while off or at info"
    );
}

#[test]
fn nested_spans_nest_by_depth() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    {
        let _outer = tracing::info_span!("outer").entered();
        tracing::debug_span!("inner").in_scope(|| {
            drop(tracing::trace_span!("leaf").entered());
        });
        drop(tracing::debug_span!("inner").entered());
    }
    let sink = drained();
    let got: Vec<(&str, u16)> = sink.marks.iter().map(|m| (name(m), m.depth)).collect();
    let want = [("leaf", 2), ("inner", 1), ("inner", 1), ("outer", 0)];
    assert_eq!(got, want, "inner spans end first, one deeper each");
    let outer = named(&sink, "outer").into_iter().next().unwrap();
    for mark in &sink.marks {
        assert!(
            outer.start <= mark.start && mark.end <= outer.end,
            "{mark:?} lies within {outer:?}"
        );
        assert_eq!(
            mark.cause, None,
            "a parent enclosing on the same thread is said by depth: {mark:?}"
        );
    }
}

#[test]
fn a_callsite_is_handed_once_with_its_definition() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    for piece in 0..3_u64 {
        drop(tracing::warn_span!(target: "store", "read", piece, bytes = tracing::field::Empty).entered());
    }
    let sink = drained();
    let reads: Vec<_> = sink.callsites.iter().filter(|(_, c)| c.name() == "read").collect();
    assert_eq!(reads.len(), 1, "one definition for three spans");
    let (_, read) = reads.first().unwrap();
    assert_eq!(read.kind(), MarkKind::Span, "a span's callsite");
    assert_eq!(read.level(), Level::Warn, "its level");
    assert_eq!(read.target(), "store", "its target");
    assert!(read.file().ends_with("spans.rs"), "its file: {}", read.file());
    assert_ne!(read.line(), 0, "its line");
    let fields: Vec<_> = read.fields().iter().map(|f| (f.name, f.kind)).collect();
    assert_eq!(fields, [("piece", ArgKind::Any), ("bytes", ArgKind::Any)], "its fields");
    assert_eq!(named(&sink, "read").len(), 3, "three marks of it");
}

#[test]
fn values_of_every_kind_and_values_recorded_later() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let span = tracing::info_span!(
        "values",
        u = 7_u64,
        i = -7_i64,
        f = 1.5_f64,
        b = true,
        s = "lane",
        d = ?(1, 2),
        late = tracing::field::Empty,
    );
    span.record("late", 9_u64);
    drop(span.enter());
    span.record("u", 8_u64);
    drop(span.enter());
    drop(span);
    let sink = drained();
    let marks = named(&sink, "values");
    assert_eq!(marks.len(), 2, "one mark per enter");
    let first = marks.first().unwrap();
    assert_eq!(arg(first, "u"), Some(&Owned::U64(7)), "u64");
    assert_eq!(arg(first, "i"), Some(&Owned::I64(-7)), "i64");
    assert_eq!(arg(first, "f"), Some(&Owned::F64(1.5)), "f64");
    assert_eq!(arg(first, "b"), Some(&Owned::Bool(true)), "bool");
    assert_eq!(arg(first, "s"), Some(&Owned::Str("lane".to_owned())), "str");
    assert_eq!(arg(first, "d"), Some(&Owned::Str("(1, 2)".to_owned())), "Debug as text");
    assert_eq!(arg(first, "late"), Some(&Owned::U64(9)), "recorded after creation");
    assert_eq!(
        arg(marks.last().unwrap(), "u"),
        Some(&Owned::U64(8)),
        "recorded between enters: the later value"
    );
    assert!(!first.args_lost, "everything fits");
}

#[test]
fn a_span_entered_again_is_a_mark_per_enter() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let span = tracing::info_span!("polled");
    for _ in 0..3 {
        drop(span.enter());
    }
    let sink = drained();
    let marks = named(&sink, "polled");
    assert_eq!(marks.len(), 3, "three enters, three marks");
    let windows: Vec<_> = marks
        .windows(2)
        .map(|w| matches!(w, [a, b] if a.end <= b.start))
        .collect();
    assert_eq!(windows, [true, true], "one after another");
}

#[test]
fn the_current_span_is_the_innermost_entered() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    assert!(tracing::Span::current().is_none(), "none before an enter");
    let outer = tracing::info_span!("outer").entered();
    let inner = tracing::info_span!("inner", n = tracing::field::Empty).entered();
    assert_eq!(
        tracing::Span::current().metadata().unwrap().name(),
        "inner",
        "the innermost"
    );
    tracing::Span::current().record("n", 3_u64);
    drop(inner);
    assert_eq!(tracing::Span::current().metadata().unwrap().name(), "outer", "back out");
    drop(outer);
    assert!(tracing::Span::current().is_none(), "none after the last exit");
    let sink = drained();
    let inner = named(&sink, "inner");
    assert_eq!(
        arg(inner.first().unwrap(), "n"),
        Some(&Owned::U64(3)),
        "recorded while entered: on the open mark"
    );
}

#[test]
fn values_past_the_room_of_a_mark_are_lost_and_flagged() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let long = "x".repeat(100);
    drop(tracing::info_span!("full", a = long.as_str(), b = long.as_str()).entered());
    let sink = drained();
    let full = named(&sink, "full").into_iter().next().unwrap();
    assert!(full.args_lost, "the second text does not fit");
    assert_eq!(arg(full, "a"), Some(&Owned::Str(long)), "the first one does");
    assert!(
        logweaver_marks::counts().args_lost.get() >= 1,
        "and the loss is counted"
    );
}
