//! The lanes of a run: how many it uses of those it may, and what each holds; read in place and from a copied folder.

use std::path::{Path, PathBuf};

use exact_units::Count;
use logweaver::{Producer, Settings, Setup};
use logweaver_answer::{About, Gap, LanesUse, LostBy, RunEnd, RunInfo, Utc, Wanted, Window};
use logweaver_marks::{Filter, Level, info, span};
use logweaver_query::ends::lanes;
use logweaver_query::filter;
use logweaver_query::find::{Found, find, projects};

use crate::find::{Writing, ready_until_closed};

/// The project a child writes with fewer lanes than it needs.
const FULL: &str = "LANES_TEST_FULL";
/// The project a child writes with lanes to spare.
const SPARE: &str = "LANES_TEST_SPARE";
const HOST: &str = "north";
const FULL_MAX: u32 = 2;

/// Logs into the project in `variable`; whether the run finished without a failed write.
fn child(variable: &str, settings: Settings) -> Option<bool> {
    let project = std::env::var_os(variable)?;
    let producer = Producer::new("app", "app_package", "1.2.3");
    let setup = Setup::new(PathBuf::from(project), producer).filter(Filter::up_to(Level::Info));
    let logging = setup.settings(settings).start().unwrap();
    let worker = std::thread::Builder::new().name("worker".to_owned());
    let work = || {
        let _outer = span!("outer");
        let _inner = span!("inner");
        info!("needs a third lane");
    };
    worker.spawn(work).unwrap().join().unwrap();
    // Answered after a drain, which writes the marks
    logging.trim().unwrap();
    ready_until_closed();
    Some(logging.finish().is_ok())
}

#[test]
#[ignore = "a child of the lanes tests; does nothing when run alone"]
fn full_child() {
    let settings = Settings {
        lanes_max: FULL_MAX,
        ..Settings::default()
    };
    let finished = child(FULL, settings);
    assert_ne!(finished, Some(true), "the finish tells of the record without a lane");
}

#[test]
#[ignore = "a child of the lanes tests; does nothing when run alone"]
fn spare_child() {
    let finished = child(SPARE, Settings::default());
    assert_ne!(finished, Some(false), "nothing fails with lanes to spare");
}

/// The project of `mailer` under `root`, written by the child `test` to its end.
fn written(root: &Path, test: &str, variable: &str) -> PathBuf {
    let project = root.join("mailer").join("log");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    Writing::start(test, variable, &project).finish();
    project
}

fn found(root: &Path) -> Found {
    let ever = Window {
        from: Utc(0),
        to: Utc(i64::MAX),
    };
    find(&[root.to_owned()], HOST, ever, &filter::Filter::new(&About::default()))
}

/// The one run under `root` and what it lacks.
fn only(root: &Path) -> (RunInfo, Vec<Gap>) {
    let found = found(root);
    assert_eq!(found.logs.len(), 1, "{found:?}");
    let (mut runs, gaps) = lanes(HOST, found.logs.first().unwrap());
    assert_eq!(runs.len(), 1, "{runs:?}");
    (runs.remove(0), gaps)
}

/// The thread, depth and marks of each lane.
fn held(lanes: &LanesUse) -> Vec<(&str, u16, u64)> {
    let mut held: Vec<_> = lanes
        .lanes
        .iter()
        .map(|lane| (lane.thread.as_str(), lane.depth, lane.records.get()))
        .collect();
    held.sort_unstable();
    held
}

#[test]
fn a_run_with_its_lanes_used_up_says_so_and_what_it_lost() {
    let root = tempfile::tempdir().unwrap();
    written(root.path(), "run_lanes::full_child", FULL);
    let (run, gaps) = only(root.path());
    let lanes = run.lanes.as_ref().unwrap();
    assert_eq!(lanes.max, Some(Count::new(FULL_MAX)), "the limit its writer kept to");
    assert_eq!(lanes.used.get(), u64::from(FULL_MAX), "{lanes:?}");
    assert_eq!(lanes.lanes.len(), 2, "{lanes:?}");
    let lost = |gap: &Gap| matches!(gap, Gap::Lost { by: LostBy::Writer, .. });
    assert!(gaps.iter().any(lost), "the record without a lane: {gaps:?}");
}

#[test]
fn each_lane_has_its_thread_and_its_first_and_last_mark() {
    let root = tempfile::tempdir().unwrap();
    written(root.path(), "run_lanes::spare_child", SPARE);
    let (run, gaps) = only(root.path());
    assert_eq!(gaps, [], "nothing was lost");
    assert_eq!(run.end, RunEnd::Finished);
    let lanes = run.lanes.as_ref().unwrap();
    assert_eq!(lanes.max, Some(Count::new(Settings::default().lanes_max)));
    assert_eq!(lanes.used.get(), 3, "{lanes:?}");
    assert_eq!(held(lanes), [("worker", 0, 1), ("worker", 1, 1), ("worker", 2, 1)]);
    assert!(lanes.lanes.is_sorted_by_key(|lane| lane.first), "{lanes:?}");
    let outer = lanes.lanes.iter().find(|lane| lane.depth == 0).unwrap();
    let event = lanes.lanes.iter().find(|lane| lane.depth == 2).unwrap();
    assert_eq!(event.first, event.last, "an instant");
    assert!(outer.first < event.first && event.last < outer.last, "{lanes:?}");
}

#[test]
fn a_copied_folder_of_pieces_is_read() {
    let root = tempfile::tempdir().unwrap();
    let project = written(root.path(), "run_lanes::spare_child", SPARE);
    let copied = tempfile::tempdir().unwrap();
    let folder = copied.path().join("from-the-hub");
    std::fs::create_dir(&folder).unwrap();
    for entry in std::fs::read_dir(&project).unwrap() {
        let entry = entry.unwrap();
        if entry.path().extension().is_some_and(|end| end == "wwt") {
            std::fs::copy(entry.path(), folder.join(entry.file_name())).unwrap();
        }
    }
    let (there, _) = only(root.path());
    let (here, _) = only(&folder);
    assert_eq!(here.place.unit, "from-the-hub", "named by its folder");
    assert_eq!(here.lanes, there.lanes);
    assert_eq!(
        projects(&folder).unwrap(),
        [("from-the-hub".to_owned(), folder.clone())]
    );
    let (named, _) = only(&project);
    assert_eq!(
        named.place.unit, "mailer",
        "a folder UNIT/log keeps the name of its unit"
    );
}

#[test]
fn a_question_for_lanes_cuts_them_to_its_limit() {
    use logweaver_answer::{Limits, Question, Sight};
    use logweaver_query::ask::{Desk, ask};
    use logweaver_query::runs::RunSource;

    let root = tempfile::tempdir().unwrap();
    written(root.path(), "run_lanes::spare_child", SPARE);
    let source = RunSource::new(HOST, vec![root.path().to_owned()]);
    let question = Question {
        window: Window {
            from: Utc(0),
            to: Utc(i64::MAX),
        },
        at: None,
        about: About::default(),
        wanted: Wanted::Lanes,
        limits: Limits {
            given_max: Count::new(1),
            ..Limits::default()
        },
    };
    let desk = Desk {
        host: HOST,
        sources: &[&source],
        sight: Sight::Plain,
        now: Utc(i64::MAX),
    };
    let answer = ask(desk, &question);
    let lanes = answer.runs.first().unwrap().lanes.as_ref().unwrap();
    assert_eq!((lanes.lanes.len(), lanes.used.get()), (1, 3));
    let cut = Gap::Cut {
        what: "lanes".to_owned(),
        given: Count::new(1),
        of: Some(Count::new(3)),
    };
    assert!(answer.gaps.contains(&cut), "{:?}", answer.gaps);
}
