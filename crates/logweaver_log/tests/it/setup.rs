//! The one-call setup with the `log` facade: `init` and a setup, and a dependency's `log` calls in the run.

use logweaver_core::MarkItemOwned;
use logweaver_marks::{CallsiteId, Filter, Level};
use shrink_wrap::prelude::*;

use crate::install;

#[test]
fn the_log_calls_of_a_dependency_reach_the_setups_run_at_its_filter() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    install();
    let logging = logweaver::setup!(&path)
        .filter(Filter::up_to(Level::Info))
        .start()
        .unwrap();
    assert_eq!(
        log::max_level(),
        log::LevelFilter::Info,
        "log's own check follows the filter"
    );
    logweaver_testkit::library::read_piece(3, exact_units::Bytes::new(4096));
    logging.finish().unwrap();

    let run = logweaver_testkit::file::read_file(&path).unwrap().unwrap();
    assert!(run.state.is_closed());
    let mut messages: Vec<(&str, Level)> = Vec::new();
    for item in run.with_dimension(logweaver::tracks::THREAD) {
        let id = MarkItemOwned::from_ww_bytes_owned(&item.payload).unwrap().callsite;
        let callsite = logweaver_marks::callsite(CallsiteId::new(id.get()).unwrap()).unwrap();
        messages.push((callsite.message(), callsite.level()));
    }
    assert_eq!(
        messages,
        [("read a piece", Level::Info)],
        "the info record, not the debug one"
    );
}
