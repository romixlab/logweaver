//! Spans on several threads at once, and parents on another thread named as causes.

use std::collections::BTreeMap;
use std::sync::Barrier;
use std::thread;

use logweaver_tracing::{Level, set_level};

use crate::{drained, install, name, named};

const THREADS: usize = 4;
const ROUNDS: usize = 100;

#[test]
fn nested_spans_on_several_threads_at_once() {
    install();
    set_level(Some(Level::Trace));
    let start = Barrier::new(THREADS);
    thread::scope(|scope| {
        for t in 0..THREADS {
            let start = &start;
            scope.spawn(move || {
                start.wait();
                for round in 0..ROUNDS {
                    let _outer = tracing::info_span!("outer", t, round).entered();
                    let _inner = tracing::debug_span!("inner").entered();
                    drop(tracing::trace_span!("leaf").entered());
                    tracing::trace!("tick");
                }
            });
        }
    });
    let sink = drained();
    let mut by_thread: BTreeMap<u32, Vec<(&str, u16)>> = BTreeMap::new();
    for mark in &sink.marks {
        by_thread
            .entry(mark.id.thread.get())
            .or_default()
            .push((name(mark), mark.depth));
        assert_eq!(mark.cause, None, "parents enclose on their own thread: {mark:?}");
    }
    assert_eq!(by_thread.len(), THREADS, "every thread's marks: {:?}", by_thread.keys());
    let round = [("leaf", 2), ("event logweaver_tracing", 2), ("inner", 1), ("outer", 0)];
    for (thread, marks) in &by_thread {
        assert_eq!(
            marks.len(),
            ROUNDS.checked_mul(round.len()).unwrap(),
            "thread {thread} made every mark"
        );
        for chunk in marks.chunks(round.len()) {
            let got: Vec<(&str, u16)> = chunk
                .iter()
                .map(|(n, d)| {
                    (
                        if n.starts_with("event ") {
                            "event logweaver_tracing"
                        } else {
                            n
                        },
                        *d,
                    )
                })
                .collect();
            assert_eq!(got, round, "thread {thread}: a round nests");
        }
    }
    let callsites: Vec<&str> = sink.callsites.iter().map(|(_, c)| c.name()).collect();
    assert_eq!(callsites.len(), 4, "four callsites, each once: {callsites:?}");
    assert_eq!(logweaver_marks::counts().dropped.get(), 0, "nothing dropped");
}

#[test]
fn a_span_made_in_a_span_and_entered_on_another_thread_names_its_parent() {
    install();
    set_level(Some(Level::Trace));
    let request = tracing::info_span!("request").entered();
    let work = tracing::info_span!("work");
    let explicit = thread::scope(|scope| {
        scope.spawn(|| {
            let _work = work.enter();
            tracing::info_span!(parent: request.id(), "explicit").id()
        });
        scope
            .spawn(|| {
                let span = tracing::info_span!(parent: request.id(), "explicit");
                drop(span.enter());
                tracing::info!(parent: request.id(), "told");
            })
            .join()
    });
    assert!(explicit.is_ok(), "the threads ran");
    drop(request);
    let sink = drained();
    let request = named(&sink, "request").into_iter().next().unwrap();
    let work = named(&sink, "work").into_iter().next().unwrap();
    assert_ne!(work.id.thread, request.id.thread, "work ran on another thread");
    assert_eq!(
        work.cause,
        Some(request.id),
        "its parent, made contextually, is its cause"
    );
    let explicit = named(&sink, "explicit");
    assert_eq!(explicit.len(), 1, "the entered one: {explicit:?}");
    assert_eq!(
        explicit.first().unwrap().cause,
        Some(request.id),
        "an explicit parent is the cause"
    );
    let told: Vec<_> = sink.marks.iter().filter(|m| name(m).starts_with("event ")).collect();
    assert_eq!(told.len(), 1, "one event");
    assert_eq!(
        told.first().unwrap().cause,
        Some(request.id),
        "an event's explicit parent is its cause"
    );
}
