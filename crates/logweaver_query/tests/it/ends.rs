//! How runs ended: in order, by SIGKILL, still running; their last lines and losses.

use std::path::{Path, PathBuf};

use exact_units::Bytes;
use logweaver::{Producer, Setup, tracks};
use logweaver_answer::{About, Gap, LostBy, RunEnd, RunInfo, Sight, ThreadUse, Utc, Window};
use logweaver_marks::{Filter, Level, info, set_target_budget};
use logweaver_query::ends::{LAST_LINES_MAX, ends};
use logweaver_query::filter;
use logweaver_query::find::{Found, find};

use crate::find::{Writing, ready_until_closed};

/// The project a child writes.
const PROJECT: &str = "ENDS_TEST_PROJECT";
/// The project a child writes that logs more than it may.
const FLOODED: &str = "ENDS_TEST_FLOODED";
const HOST: &str = "north";
/// Records of the child's own thread before its last one.
const STEPS: u64 = 30;
/// Records of the child in all: its last one, three of its worker, one of a thread without a name.
const RECORDS: u64 = STEPS + 5;
/// Records the flooding child makes.
const FLOOD: u64 = 5_000;

fn setup(project: impl Into<PathBuf>) -> Setup {
    Setup::new(project, Producer::new("app", "app_package", "1.2.3")).filter(Filter::up_to(Level::Info))
}

#[test]
#[ignore = "the child of the ends tests; does nothing when run alone"]
fn ends_child() {
    let Some(project) = std::env::var_os(PROJECT) else {
        return;
    };
    let logging = setup(project).start().unwrap();
    for n in 0..STEPS {
        info!("step {n}");
    }
    let worker = std::thread::Builder::new().name("worker".to_owned());
    worker
        .spawn(|| (0..3).for_each(|_| info!("worked")))
        .unwrap()
        .join()
        .unwrap();
    std::thread::spawn(|| info!("unnamed")).join().unwrap();
    info!("the last one");
    // Answered after a drain, which writes the marks
    logging.trim().unwrap();
    ready_until_closed();
    logging.finish().unwrap();
}

#[test]
#[ignore = "the flooding child of the ends tests; does nothing when run alone"]
fn flooding_child() {
    let Some(project) = std::env::var_os(FLOODED) else {
        return;
    };
    set_target_budget(Some(Bytes::new(1 << 10)));
    let logging = setup(project).start().unwrap();
    for _ in 0..FLOOD {
        info!("flood");
    }
    logging.trim().unwrap();
    ready_until_closed();
    logging.finish().unwrap();
}

/// The child `test` logging into the log of `mailer` under `root`.
fn writing(root: &Path, test: &str, variable: &str) -> Writing {
    let folder = root.join("mailer");
    std::fs::create_dir_all(&folder).unwrap();
    Writing::start(test, variable, &folder.join("log"))
}

fn found(root: &Path) -> Found {
    let ever = Window {
        from: Utc(0),
        to: Utc(i64::MAX),
    };
    find(&[root.to_owned()], HOST, ever, &filter::Filter::new(&About::default()))
}

/// The runs of the one log under `root`, and what they lack.
fn infos(root: &Path) -> (Vec<RunInfo>, Vec<Gap>) {
    let found = found(root);
    ends(HOST, found.logs.first().unwrap(), Sight::Private)
}

fn records(run: &RunInfo, thread: &str) -> Option<u64> {
    let named = run.threads.iter().find(|used| used.thread == thread);
    named.map(|used| used.records.get())
}

#[test]
fn a_run_gives_its_end_its_last_lines_and_its_threads() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "ends::ends_child", PROJECT).finish();
    let (runs, gaps) = infos(root.path());
    assert_eq!(gaps, [], "nothing was lost");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = runs.first().unwrap();
    assert_eq!((run.place.host.as_str(), run.place.unit.as_str()), (HOST, "mailer"));
    assert_eq!(run.end, RunEnd::Finished);
    assert!(run.version.starts_with("1.2.3"), "{}", run.version);

    assert_eq!(run.last_lines.len(), LAST_LINES_MAX, "of {STEPS} and more");
    assert!(run.last_lines.is_sorted_by_key(|line| line.at), "the oldest first");
    assert_eq!(run.last_lines.last().unwrap().message, "the last one");
    assert!(
        run.last_lines.iter().all(|line| line.place == run.place),
        "lines and run join"
    );
    assert_eq!(run.last, run.last_lines.last().map(|line| line.at));

    assert_eq!(records(run, "worker"), Some(3));
    let all: u64 = run.threads.iter().map(|used| used.records.get()).sum();
    assert_eq!(all, RECORDS, "{:?}", run.threads);
    let in_run = |used: &ThreadUse| used.first <= used.last && Some(used.last) <= run.last;
    assert!(run.threads.iter().all(in_run), "{:?}", run.threads);
    assert!(
        run.threads
            .is_sorted_by_key(|used| std::cmp::Reverse(used.records.get())),
        "the busiest first"
    );
}

#[test]
fn threads_without_a_name_are_one() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "ends::ends_child", PROJECT).finish();
    let (runs, _) = infos(root.path());
    let run = runs.first().unwrap();
    assert!(
        records(run, tracks::SHARED).is_some_and(|n| n >= 1),
        "{:?}",
        run.threads
    );
    let shared = run.threads.iter().filter(|used| tracks::is_shared(&used.thread));
    assert_eq!(shared.count(), 1, "{:?}", run.threads);
}

#[test]
fn runs_come_by_start_each_with_its_own_end() {
    let root = tempfile::tempdir().unwrap();
    let killed = writing(root.path(), "ends::ends_child", PROJECT);
    killed.wait_written(RECORDS);
    killed.kill();
    writing(root.path(), "ends::ends_child", PROJECT).finish();
    let (runs, _) = infos(root.path());
    let ends: Vec<_> = runs.iter().map(|run| run.end).collect();
    assert_eq!(ends, [RunEnd::Killed, RunEnd::Finished]);
    for run in &runs {
        assert_eq!(run.last_lines.last().unwrap().message, "the last one");
        assert!(
            run.last_lines.iter().all(|line| line.place == run.place),
            "only its own lines"
        );
    }
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "only Linux tells a run still written")]
fn a_run_still_written_gives_its_lines_so_far() {
    let root = tempfile::tempdir().unwrap();
    let mailer = writing(root.path(), "ends::ends_child", PROJECT);
    mailer.wait_written(RECORDS);
    let (runs, gaps) = infos(root.path());
    mailer.finish();
    assert_eq!(gaps, [], "a live log is no gap");
    let run = runs.first().unwrap();
    assert_eq!(run.end, RunEnd::Running);
    assert_eq!(run.last_lines.last().unwrap().message, "the last one");
}

#[test]
fn every_record_a_flood_made_is_kept_or_counted_as_lost() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "ends::flooding_child", FLOODED).finish();
    let (runs, gaps) = infos(root.path());
    let run = runs.first().unwrap();
    let mut lost = 0;
    let mut over_budget = 0;
    for gap in &gaps {
        if let Gap::Lost { place, by, count } = gap {
            assert_eq!(*place, run.place);
            lost += count.get();
            if matches!(by, LostBy::Budget(target) if target.ends_with("ends")) {
                over_budget += 1;
            }
        }
    }
    assert_eq!(over_budget, 1, "one gap for the target, not one per drain: {gaps:?}");
    let kept: u64 = run.threads.iter().map(|used| used.records.get()).sum();
    assert_eq!(kept + lost, FLOOD, "{gaps:?}");
}

#[test]
fn a_run_whose_files_are_gone_is_still_told() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "ends::ends_child", PROJECT).finish();
    let found = found(root.path());
    let log = found.logs.first().unwrap();
    std::fs::remove_dir_all(&log.path).unwrap();
    let (runs, gaps) = ends(HOST, log, Sight::Plain);
    let run = runs.first().unwrap();
    assert_eq!((run.end, run.last), (RunEnd::Finished, log.runs.first().unwrap().last));
    assert_eq!((run.last_lines.len(), run.threads.len()), (0, 0));
    assert!(!gaps.is_empty(), "what is missing is named");
}
