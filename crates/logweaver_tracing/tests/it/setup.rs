//! The one-call setup beside an application's own `tracing` stack: a Registry, an `EnvFilter`, fmt and the layer.
//!
//! Two global filters, `EnvFilter` and `layer()`'s marks filter, both decide for every layer: fmt prints and the run
//! records what both select. Behind per-layer filters, `EnvFilter` on fmt and `layer_own_filter()`, each decides for
//! its own layer alone.

use std::path::Path;

use logweaver_core::MarkItemOwned;
use logweaver_marks::{CallsiteId, Filter, Level};
use shrink_wrap::prelude::*;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{EnvFilter, Layer};

use crate::layer::{Printed, fmt_into};

/// A span and an event at info, an event and a span at debug.
#[cfg(test)]
fn work() {
    let _info = tracing::info_span!("info_span").entered();
    tracing::info!("info event");
    tracing::debug!("debug event");
    drop(tracing::debug_span!("debug_span").entered());
}

/// The name and level of each mark the run at `path` holds, named by this process's callsites.
#[cfg(test)]
fn recorded(path: &Path) -> Vec<(&'static str, Level)> {
    let run = logweaver_testkit::file::read_file(path).unwrap().unwrap();
    assert!(run.state.is_closed(), "the guard closed the run");
    run.with_dimension(logweaver::tracks::THREAD)
        .map(|i| MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap().callsite.get())
        .map(|id| logweaver_marks::callsite(CallsiteId::new(id).unwrap()).unwrap())
        .map(|c| (c.name(), c.level()))
        .collect()
}

/// Installs a Registry with `EnvFilter` of `directives` as a global filter, fmt and `layer()`, starts a setup at
/// `path` with the marks' filter `marks`, works and finishes.
#[cfg(test)]
fn two_global_filters(directives: &str, marks: Level, path: &Path) -> (Printed, Vec<(&'static str, Level)>) {
    let printed = Printed::default();
    let stack = tracing_subscriber::registry()
        .with(EnvFilter::new(directives))
        .with(fmt_into(printed.clone()))
        .with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(stack).unwrap();
    let logging = logweaver::setup!(path).filter(Filter::up_to(marks)).start().unwrap();
    work();
    logging.finish().unwrap();
    (printed, recorded(path))
}

/// fmt printed the info event alone.
#[cfg(test)]
fn printed_info_alone(printed: &Printed) {
    assert_eq!(printed.lines_with("info event"), 1, "fmt printed: {}", printed.text());
    assert_eq!(printed.lines_with("debug event"), 0, "fmt printed: {}", printed.text());
}

/// The run holds the info span and event alone.
#[cfg(test)]
fn recorded_info_alone(marks: &[(&'static str, Level)]) {
    assert_eq!(marks.len(), 2, "the info span and event: {marks:?}");
    assert!(marks.iter().all(|(_, level)| *level == Level::Info), "{marks:?}");
    assert!(marks.iter().any(|(name, _)| *name == "info_span"), "{marks:?}");
}

#[test]
fn a_finer_env_filter_leaves_fmt_and_the_run_at_the_marks_filter() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    let (printed, marks) = two_global_filters("debug", Level::Info, &path);
    printed_info_alone(&printed);
    recorded_info_alone(&marks);
    let run = logweaver_testkit::file::read_file(&path).unwrap().unwrap();
    assert_eq!(
        run.record.producer.id, "logweaver_tracing",
        "the calling crate, not logweaver"
    );
}

#[test]
fn a_finer_marks_filter_leaves_fmt_and_the_run_at_the_env_filter() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    let (printed, marks) = two_global_filters("info", Level::Debug, &path);
    printed_info_alone(&printed);
    recorded_info_alone(&marks);
}

#[test]
fn per_layer_filters_select_for_fmt_and_the_run_apart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    let printed = Printed::default();
    let stack = tracing_subscriber::registry()
        .with(fmt_into(printed.clone()).with_filter(EnvFilter::new("debug")))
        .with(logweaver_tracing::layer_own_filter());
    tracing::subscriber::set_global_default(stack).unwrap();
    let logging = logweaver::setup!(&path)
        .filter(Filter::up_to(Level::Info))
        .start()
        .unwrap();
    work();
    logging.finish().unwrap();

    assert_eq!(printed.lines_with("info event"), 1, "fmt printed: {}", printed.text());
    assert_eq!(
        printed.lines_with("debug event"),
        1,
        "EnvFilter's debug: {}",
        printed.text()
    );
    recorded_info_alone(&recorded(&path));
}
