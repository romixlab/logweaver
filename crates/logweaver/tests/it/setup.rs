//! The one-call setup: a guard that opens a run, starts the drain thread and ends both, by finish or by drop.

use std::path::Path;
use std::process::Stdio;

use logweaver::{FinishError, Producer, Settings, Setup, StartError, WriteError};
use logweaver_marks::{Filter, Level, debug, info, span, warn};

use crate::common::read_file;

const ROLE: &str = "LOGWEAVER_TEST_SETUP_PROJECT";

/// A setup of a run at `path` by the producer `app`, its filter up to info.
fn app(path: &Path) -> Setup {
    let producer = Producer::new("app", "app_package", "1.2.3-rc.1+build.7").git_sha("4f2a9c1");
    Setup::new(path, producer).filter(Filter::up_to(Level::Info))
}

#[test]
fn finish_closes_the_run_that_names_the_producer_and_holds_what_the_filter_selects() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    let logging = app(&path).start().unwrap();
    assert_eq!(logging.path(), Some(path.as_path()));
    info!("setup.info");
    debug!("setup.debug");
    logging.finish().unwrap();

    let (run, marks) = read_file(&path);
    assert!(run.state.is_closed(), "closed by finish");
    assert!(!run.state.ended_aborted(), "a clean close");
    let producer = &run.record.producer;
    assert_eq!(producer.id, "app");
    assert_eq!(producer.version.crate_id, "app_package");
    let version = &producer.version.version;
    assert_eq!((version.major.0, version.minor.0, version.patch.0), (1, 2, 3));
    assert_eq!(version.pre.as_deref(), Some("rc.1"));
    assert_eq!(version.build.as_deref(), Some("build.7"));
    assert_eq!(producer.git_sha, "4f2a9c1");
    assert_eq!(marks, ["setup.info"], "the info mark, not the debug one");
}

#[test]
fn a_start_while_a_guard_lives_is_refused_and_one_after_its_end_starts() {
    let root = tempfile::tempdir().unwrap();
    let first = app(&root.path().join("first.wwt")).start().unwrap();
    let second = app(&root.path().join("second.wwt")).start();
    assert!(matches!(second, Err(StartError::Running)), "{second:?}");
    assert!(
        !root.path().join("second.wwt").exists(),
        "a refused start creates no file"
    );
    first.finish().unwrap();
    app(&root.path().join("third.wwt")).start().unwrap().finish().unwrap();
}

#[test]
fn a_failed_start_gives_the_claim_back() {
    let root = tempfile::tempdir().unwrap();
    let bad = Setup::new(root.path().join("bad.wwt"), Producer::new("app", "app", "1.x"));
    assert!(matches!(bad.start(), Err(StartError::Version(v)) if v == "1.x"));
    let exists = root.path().join("exists.wwt");
    std::fs::write(&exists, b"").unwrap();
    assert!(matches!(app(&exists).start(), Err(StartError::Store(_))));
    app(&root.path().join("app.wwt")).start().unwrap().finish().unwrap();
}

/// Writes a record deeper than the writer's `depth_max`: the writer's first error.
fn too_deep(path: &Path) -> logweaver::Logging {
    let settings = Settings {
        depth_max: 1,
        ..Settings::default()
    };
    let logging = app(path).settings(settings).start().unwrap();
    {
        let _outer = span!("outer");
        info!("too.deep");
    }
    logging
}

#[test]
fn finish_returns_a_failed_write_and_still_closes_the_run() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    let finished = too_deep(&path).finish();
    assert!(
        matches!(
            &finished,
            Err(FinishError::Write { first: WriteError::TooDeep { depth: 1 }, lost }) if lost.get() == 1
        ),
        "the first error and the record at depth 1: {finished:?}"
    );
    let (run, marks) = read_file(&path);
    assert!(run.state.is_closed(), "closed after the failure");
    assert_eq!(marks, ["outer"], "what was written");
}

#[test]
fn a_dropped_guard_keeps_its_error_and_closes_the_run() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app.wwt");
    assert_eq!(logweaver::drop_failures().get(), 0);
    drop(too_deep(&path));
    assert_eq!(logweaver::drop_failures().get(), 1);
    let kept = logweaver::take_drop_failure();
    assert!(matches!(kept, Some(FinishError::Write { .. })), "{kept:?}");
    assert!(logweaver::take_drop_failure().is_none(), "taken once");
    assert!(read_file(&path).0.state.is_closed(), "closed by the drop");
}

/// The child: logs with the defaults into the project file `ROLE` names, and ends by dropping the guard.
#[test]
#[ignore = "the child of the environment test; does nothing when run alone"]
fn setup_child() {
    let Some(path) = std::env::var_os(ROLE) else { return };
    let _logging = logweaver::setup!(&path).start().unwrap();
    warn!("child.warn");
    info!("child.info");
}

#[test]
fn the_default_filter_comes_from_the_environment_and_the_producer_from_the_calling_crate() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("child.wwt");
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["setup::setup_child", "--exact", "--ignored", "--test-threads=1"]);
    for (k, _) in std::env::vars_os() {
        if k.to_str()
            .is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST") || k.starts_with("LOGWEAVER"))
        {
            cmd.env_remove(k);
        }
    }
    let status = cmd
        .env(ROLE, &path)
        .env(logweaver_marks::FILTER_ENV, "warn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    let (run, marks) = read_file(&path);
    assert!(run.state.is_closed(), "closed by the drop");
    assert_eq!(marks, ["child.warn"], "LOGWEAVER_LOG=warn");
    let producer = &run.record.producer;
    assert_eq!(producer.id, env!("CARGO_PKG_NAME"), "no binary: the package");
    assert_eq!(producer.version.crate_id, env!("CARGO_PKG_NAME"));
    let version = &producer.version.version;
    let want: Vec<u32> = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|n| n.parse().unwrap())
        .collect();
    assert_eq!(vec![version.major.0, version.minor.0, version.patch.0], want);
}
