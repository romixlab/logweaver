//! W3C traces: continued from a `traceparent` field, inherited across threads and polls, started at roots on demand.

use std::thread;

use logweaver_marks::trace::{self, TraceContext, parse_traceparent};
use logweaver_marks::{Filter, Level, set_filter};
use logweaver_tracing::MarksSubscriber;
use tracing_subscriber::layer::SubscriberExt;

use crate::{arg, drained, install, named};

const HEADER: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

#[cfg(test)]
fn remote() -> TraceContext {
    parse_traceparent(HEADER).unwrap()
}

#[test]
fn a_span_continues_the_trace_its_field_names() {
    install();
    set_filter(Filter::up_to(Level::Info));
    let request = tracing::info_span!("request", traceparent = %HEADER, bytes = 7_u64);
    let handed_on = request.in_scope(trace::current).unwrap();
    assert_eq!(handed_on.trace_id, remote().trace_id);
    let sink = drained();
    let mark = named(&sink, "request").into_iter().next().unwrap();
    let recorded = mark.trace.unwrap();
    assert_eq!(recorded.trace_id, remote().trace_id);
    assert_eq!(recorded.parent, Some(remote().parent_id), "the caller's span");
    assert_eq!(arg(mark, "traceparent"), None, "the trace is no value of the span");
    assert!(arg(mark, "bytes").is_some(), "the fields beside it stay");
}

#[test]
fn text_that_is_no_context_gives_no_trace() {
    install();
    set_filter(Filter::up_to(Level::Info));
    drop(tracing::info_span!("request", traceparent = "nonsense").entered());
    let sink = drained();
    assert_eq!(named(&sink, "request").first().unwrap().trace, None);
}

#[test]
fn work_spawned_from_a_span_stays_in_its_trace() {
    install();
    set_filter(Filter::up_to(Level::Info));
    let request = tracing::info_span!("request", traceparent = HEADER);
    let (spawned, by_name) = request.in_scope(|| {
        let nested = tracing::info_span!("nested").entered();
        let spawned = tracing::info_span!("spawned");
        drop(nested);
        (spawned, tracing::info_span!(parent: &request, "by_name"))
    });
    thread::spawn(move || {
        drop(spawned.entered());
        drop(by_name.entered());
    })
    .join()
    .unwrap();
    let sink = drained();
    assert_eq!(
        named(&sink, "nested").first().unwrap().trace,
        None,
        "nested in the trace on its thread"
    );
    let parent = |name| {
        let recorded = named(&sink, name).first().unwrap().trace.unwrap();
        assert_eq!(recorded.trace_id, remote().trace_id, "{name}");
        recorded.parent
    };
    let id = |name| trace::span_id(named(&sink, name).first().unwrap().id);
    assert_eq!(parent("spawned"), id("nested"));
    assert_eq!(parent("by_name"), id("request"));
}

#[test]
fn roots_start_a_trace_when_asked() {
    tracing::subscriber::set_global_default(MarksSubscriber::new().traced()).unwrap();
    set_filter(Filter::up_to(Level::Info));
    let turn = tracing::info_span!("turn");
    let first = turn.in_scope(trace::current).unwrap();
    let again = thread::spawn(move || turn.in_scope(trace::current))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(first.trace_id, again.trace_id, "each poll is in the one trace");
    let other = tracing::info_span!("turn").in_scope(trace::current).unwrap();
    assert_ne!(first.trace_id, other.trace_id, "each root has its own");
    let sink = drained();
    let parents: Vec<_> = named(&sink, "turn").iter().map(|m| m.trace.unwrap().parent).collect();
    assert_eq!(
        parents.iter().filter(|p| p.is_none()).count(),
        2,
        "two roots: {parents:?}"
    );
    assert!(parents.contains(&Some(first.parent_id)), "a later poll names the first");
}

#[test]
fn without_being_asked_a_root_has_no_trace() {
    install();
    set_filter(Filter::up_to(Level::Info));
    assert_eq!(tracing::info_span!("turn").in_scope(trace::current), None);
}

#[test]
fn the_layer_starts_traces_too() {
    let stack = tracing_subscriber::registry().with(logweaver_tracing::layer().traced());
    tracing::subscriber::set_global_default(stack).unwrap();
    set_filter(Filter::up_to(Level::Info));
    assert!(tracing::info_span!("turn").in_scope(trace::current).is_some());
}
