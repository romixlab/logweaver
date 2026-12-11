//! Spans on several threads at once, and parents on another thread named as causes.

use std::collections::BTreeMap;
use std::sync::Barrier;
use std::thread;

use logweaver_marks::{Filter, Level, set_filter};

use logweaver_marks::fakes::Owned;

use crate::{arg, drained, install, name, named, text};

const THREADS: usize = 4;
const ROUNDS: usize = 100;

#[test]
fn nested_spans_on_several_threads_at_once() {
    install();
    set_filter(Filter::up_to(Level::Trace));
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
    set_filter(Filter::up_to(Level::Trace));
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

#[test]
fn a_span_moved_to_another_thread_keeps_its_values_and_closes_there() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let span = tracing::info_span!("moved", n = 7_u64, later = tracing::field::Empty);
    let ran = thread::spawn(move || {
        span.record("later", "set there");
        drop(span.enter());
        drop(span);
    })
    .join();
    assert!(ran.is_ok(), "the thread ran");
    let sink = drained();
    let moved = named(&sink, "moved");
    let mark = moved.first().unwrap();
    assert_eq!(arg(mark, "n"), Some(&Owned::U64(7)), "its value from its creation");
    assert_eq!(
        text(arg(mark, "later")),
        Some("set there"),
        "and the one recorded there"
    );
    assert_eq!(logweaver_tracing::counts().spans_lost.get(), 0);
}

#[test]
fn a_cloned_span_entered_on_several_threads_while_one_records() {
    const RECORDS: u64 = 20;
    install();
    set_filter(Filter::up_to(Level::Trace));
    let span = tracing::info_span!("shared", n = 0_u64);
    let start = Barrier::new(THREADS);
    thread::scope(|scope| {
        for t in 0..THREADS {
            let (span, start) = (span.clone(), &start);
            scope.spawn(move || {
                start.wait();
                if t == 0 {
                    for n in 1..=RECORDS {
                        span.record("n", n);
                    }
                }
                for _ in 0..ROUNDS {
                    drop(span.enter());
                }
            });
        }
    });
    drop(span);
    let sink = drained();
    let shared = named(&sink, "shared");
    assert_eq!(
        shared.len(),
        THREADS.checked_mul(ROUNDS).unwrap(),
        "every enter is a mark"
    );
    for mark in shared {
        let n = match arg(mark, "n") {
            Some(Owned::U64(n)) => Some(*n),
            _ => None,
        };
        assert!(
            n.is_some_and(|n| n <= RECORDS),
            "a value written on every mark, never a torn one: {mark:?}"
        );
    }
    assert_eq!(logweaver_tracing::counts().spans_lost.get(), 0);
}

#[test]
fn spans_past_a_threads_slab_are_kept_aside_and_recorded() {
    // More than the slots of a thread's slab, open at once.
    const OPEN: u64 = 1000;
    install();
    set_filter(Filter::up_to(Level::Trace));
    let spans: Vec<tracing::Span> = (0..OPEN).map(|i| tracing::info_span!("many", i)).collect();
    let moved = thread::spawn(move || {
        for span in &spans {
            drop(span.enter());
        }
    })
    .join();
    assert!(moved.is_ok(), "entered on another thread, closed there");
    let sink = drained();
    let many = named(&sink, "many");
    let got: Vec<u64> = many
        .iter()
        .filter_map(|m| match arg(m, "i") {
            Some(Owned::U64(i)) => Some(*i),
            _ => None,
        })
        .collect();
    assert_eq!(
        got,
        (0..OPEN).collect::<Vec<_>>(),
        "every span with its value, in order"
    );
    assert_eq!(logweaver_tracing::counts().spans_lost.get(), 0);
    let again = tracing::info_span!("again");
    assert!(again.id().is_some(), "the slots of the closed spans are free again");
}
