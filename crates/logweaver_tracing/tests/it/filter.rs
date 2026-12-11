//! The marks' filter on `tracing`'s callsites: targets, the interest cache rebuilt on a replace, replaces while
//! threads trace.

use std::sync::Barrier;
use std::thread;

use exact_units::Bytes;
use logweaver_marks::{Filter, set_filter, set_thread_buffer};

use crate::{drained, install, named};

fn trace_all() {
    drop(tracing::info_span!(target: "ww_tape::read", "read").entered());
    drop(tracing::trace_span!(target: "ww_tape::read::piece", "piece").entered());
    drop(tracing::debug_span!(target: "ww_tape::write", "write").entered());
    drop(tracing::info_span!(target: "app", "frame").entered());
}

/// The names of the spans `trace_all` makes that were recorded, in its order.
fn recorded() -> Vec<&'static str> {
    let sink = drained();
    ["read", "piece", "write", "frame"]
        .into_iter()
        .filter(|name| !named(&sink, name).is_empty())
        .collect()
}

#[test]
fn directives_select_tracing_callsites_by_target() {
    install();
    set_filter("warn,ww_tape::read=trace,ww_tape=info".parse().unwrap());
    trace_all();
    assert_eq!(
        recorded(),
        ["read", "piece"],
        "write's debug past info, the app's info past warn"
    );
}

#[test]
fn a_replace_rebuilds_the_interest_cache() {
    install();
    set_filter(Filter::OFF);
    trace_all();
    assert!(recorded().is_empty(), "every callsite cached as never");

    set_filter("ww_tape=debug".parse().unwrap());
    trace_all();
    assert_eq!(recorded(), ["read", "write"], "turned on by the replace");
    assert!(
        tracing::enabled!(target: "ww_tape::x", tracing::Level::DEBUG),
        "enabled at the target's level"
    );
    assert!(
        !tracing::enabled!(target: "app", tracing::Level::ERROR),
        "no default level"
    );

    set_filter("info,ww_tape=off".parse().unwrap());
    trace_all();
    assert_eq!(recorded(), ["frame"], "ww_tape off, the default on");
    assert_eq!(
        tracing::level_filters::LevelFilter::current(),
        tracing::level_filters::LevelFilter::INFO,
        "the level hint follows the filter"
    );
}

/// Spans each thread makes between two barriers.
const SPANS_PER_THREAD: usize = 500;
const THREADS: usize = 4;

#[test]
fn a_replace_while_threads_trace_holds_once_they_synchronize() {
    install();
    set_thread_buffer(Bytes::new(16 << 20));
    let on: Filter = "race=trace".parse().unwrap();
    let paused = Barrier::new(THREADS + 1);
    let replaced = Barrier::new(THREADS + 1);
    let traced = Barrier::new(THREADS + 1);
    let make = || drop(tracing::info_span!(target: "race", "race").entered());
    thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                // Traces while the main thread replaces the filter over and over.
                for _ in 0..SPANS_PER_THREAD * 5 {
                    make();
                }
                for _ in 0..2 {
                    paused.wait();
                    replaced.wait();
                    for _ in 0..SPANS_PER_THREAD {
                        make();
                    }
                    traced.wait();
                }
            });
        }
        for i in 0..100 {
            set_filter(if i % 2 == 0 { on.clone() } else { Filter::OFF });
        }
        paused.wait();
        drained();
        set_filter(on.clone());
        replaced.wait();
        traced.wait();
        assert_eq!(
            named(&drained(), "race").len(),
            SPANS_PER_THREAD * THREADS,
            "every span after the replace to on"
        );
        paused.wait();
        set_filter(Filter::OFF);
        replaced.wait();
        traced.wait();
        assert!(named(&drained(), "race").is_empty(), "no span after the replace to off");
    });
    assert_eq!(logweaver_marks::counts().dropped.get(), 0, "no record dropped");
}
