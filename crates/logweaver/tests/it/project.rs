//! One project per application across starts: restarts continue it, a crash is recovered, another process takes the
//! next free project (CAP-22).

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};

use eventfull_core::{Actor, ActorId};
use eventfull_store::{ProjectFile, ProjectLayout, ProjectOptions};
use logweaver::{Logging, PassedWhy, Producer, RunBefore, Setup};
use logweaver_core::InstanceOwned;
use logweaver_marks::{Filter, Level, info};
use shrink_wrap::prelude::*;
use ww_tape::piece::{PieceHeadBlock, piece_head_len, write_piece_head};
use ww_tape::{Block, BlockId, ItemNum, OwnerId, TrackHash, TrackId, TrackNum, TrackStart, block_len};

use crate::common::TestNow;

const ROLE: &str = "LOGWEAVER_TEST_PROJECT_CHILD";
/// The day every start of these tests is made on.
const DAY: &str = "2030-03-01T12:00:00Z";

/// A setup of the application `app` at `path`, on the test's day.
fn app(path: &Path) -> Setup {
    let producer = Producer::new("app", "app_package", "1.0.0");
    Setup::new(path, producer)
        .filter(Filter::up_to(Level::Info))
        .now(TestNow::at(DAY))
}

/// The project at `path`, opened and held as another process holds it.
fn hold(path: &Path) -> ProjectFile {
    let mut options = ProjectOptions::new(
        Actor {
            id: ActorId(1),
            session: 0,
        },
        "other",
    );
    options.layout = ProjectLayout::Pieces;
    match ProjectFile::open(path, options.clone()) {
        Ok(project) => project,
        Err(_) => ProjectFile::create(path, options).unwrap(),
    }
}

/// The pieces of the closed project at `path`, listed by opening it.
fn pieces(path: &Path) -> Vec<eventfull_store::PieceListed> {
    let project = hold(path);
    let pieces = project.pieces().unwrap();
    project.close().unwrap();
    pieces
}

/// The instance each run of the project at `path` records, in the order the runs began.
fn instances(path: &Path) -> Vec<InstanceOwned> {
    let state = ProjectFile::read_state(path).unwrap();
    let store = eventfull_store::Store::open(path, eventfull_store::StoreOptions::deterministic()).unwrap();
    let mut runs: Vec<_> = state.runs.iter().collect();
    runs.sort_by_key(|(_, run)| run.opened);
    runs.into_iter()
        .map(|(id, _)| {
            let record = store.run_record(*id).unwrap();
            InstanceOwned::from_ww_bytes_owned(&record.application.unwrap().value).unwrap()
        })
        .collect()
}

#[test]
fn two_starts_in_a_day_write_two_runs_into_one_piece_of_one_project() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    for mark in ["first", "second"] {
        let logging = app(&path).start().unwrap();
        assert_eq!(logging.path(), Some(path.as_path()));
        info!("project.mark", which: str = mark);
        logging.finish().unwrap();
    }
    let state = ProjectFile::read_state(&path).unwrap();
    assert_eq!(state.runs.len(), 2, "one run per start");
    assert!(state.runs.values().all(|r| r.is_closed()), "both closed");
    let pieces = pieces(&path);
    assert_eq!(pieces.len(), 1, "one day, one piece: {pieces:?}");
    assert_eq!(pieces.first().unwrap().label.as_deref(), Some("2030-03-01"));
}

#[test]
fn a_held_project_sends_the_start_to_the_next_free_one_and_the_run_records_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let held = hold(&path);
    let logging = app(&path).start().unwrap();
    let taken = root.path().join("app_1");
    assert_eq!(logging.path(), Some(taken.as_path()));
    logging.finish().unwrap();
    held.close().unwrap();
    assert_eq!(instances(&taken), [InstanceOwned { id: None, fallback: 1 }]);

    // the instance's own project, then a numbered one while another process holds it
    let own = root.path().join("app-east");
    for (want, fallback) in [(own.clone(), 0), (root.path().join("app-east_1"), 1)] {
        let held = (fallback == 1).then(|| hold(&own));
        let logging = app(&path).instance("east").start().unwrap();
        assert_eq!(logging.path(), Some(want.as_path()));
        logging.finish().unwrap();
        if let Some(held) = held {
            held.close().unwrap();
        }
        let id = Some("east".to_owned());
        assert_eq!(instances(&want).last(), Some(&InstanceOwned { id, fallback }));
    }
}

#[test]
fn a_start_with_every_project_held_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let max = std::num::NonZeroU16::new(2).unwrap();
    let held = [hold(&path), hold(&root.path().join("app_1"))];
    let refused = app(&path).instances_max(max).start();
    assert!(
        matches!(refused, Err(logweaver::StartError::Held { tried }) if tried == max),
        "{refused:?}"
    );
    for project in held {
        project.close().unwrap();
    }
}

/// The piece files of the project at `path` with their bytes, by name.
fn files(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|file| (file.clone(), std::fs::read(&file).unwrap()))
        .collect();
    files.sort();
    files
}

/// Makes the project at `path` with one run, then damages its head, which no open repairs. Its files as they are then.
fn damaged(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    app(path).start().unwrap().finish().unwrap();
    let (file, mut bytes) = files(path).pop().unwrap();
    bytes.iter_mut().take(64).for_each(|byte| *byte ^= 0xff);
    std::fs::write(file, bytes).unwrap();
    files(path)
}

/// Puts a project at `path` as logweaver 0.9.3 with eventfull 0.130 wrote it: one closed run of one mark, of
/// `eventfull_core` w4.15. Its files.
fn of_an_older_build(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    std::fs::create_dir(path).unwrap();
    std::fs::write(
        path.join("00000000-2026-12-23.wwt"),
        include_bytes!("data/project-eventfull-0.130.wwt"),
    )
    .unwrap();
    files(path)
}

/// Gives the project of [`of_an_older_build`] at `path` the head of a piece cut after 800 tracks: a row for each of them.
/// Its files.
fn with_a_long_head(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let (file, bytes) = files(path).remove(0);
    let (head, rest) = bytes.split_at(block_len(&bytes).unwrap());
    let block = Block::read(head).unwrap();
    let track = |number: u32| TrackStart {
        track_id: TrackId::new(u64::from(number)),
        track_number: TrackNum::try_new(number).unwrap(),
        next_item: ItemNum::new(0),
        from_tick: 0,
        owner: OwnerId([1; 32]),
        hash: TrackHash([0; 32]),
        incomplete: false,
        not_carried: false,
        keys_carried: false,
    };
    let tracks: Vec<_> = (1..=800).map(track).collect();
    let mut long = vec![0; piece_head_len(tracks.len())];
    let head = PieceHeadBlock::read(&block).unwrap().head();
    let id = BlockId {
        session: block.session,
        seq: block.seq,
    };
    write_piece_head(&mut long, id, &head, &tracks).unwrap();
    assert!(long.len() > 64 << 10, "longer than the first read");
    long.extend_from_slice(rest);
    std::fs::write(file, long).unwrap();
    files(path)
}

#[test]
fn a_project_of_an_older_format_is_known_behind_a_long_head() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    of_an_older_build(&path);
    let before = with_a_long_head(&path);
    let logging = app(&path).start().unwrap();
    assert_eq!(logging.path(), Some(root.path().join("app_1").as_path()));
    let passed = logging.passed_over().first().unwrap();
    assert!(
        matches!(&passed.why, PassedWhy::OtherFormat { krate: "eventfull_core", project, .. }
            if project.to_string() == "w4.15"),
        "{passed:?}"
    );
    logging.finish().unwrap();
    assert_eq!(files(&path), before, "not a byte is added");
}

#[test]
fn a_project_that_cannot_be_read_is_left_and_the_log_goes_into_the_next_one() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let before = damaged(&path);
    let next = root.path().join("app_1");
    // the second start tries the first project again and continues the numbered one
    for runs in 1..=2 {
        let logging = app(&path).start().unwrap();
        assert_eq!(logging.path(), Some(next.as_path()));
        assert_eq!(logging.passed_over().len(), 1, "{:?}", logging.passed_over());
        let passed = logging.passed_over().first().unwrap();
        assert_eq!(passed.path, path);
        assert!(matches!(passed.why, PassedWhy::Unreadable(_)), "{passed:?}");
        assert!(passed.to_string().contains(path.to_str().unwrap()), "{passed}");
        info!("project.mark");
        logging.finish().unwrap();
        assert_eq!(ProjectFile::read_state(&next).unwrap().runs.len(), runs);
        assert_eq!(files(&path), before, "left as it is");
    }
    assert_eq!(
        instances(&next),
        [1, 1].map(|fallback| InstanceOwned { id: None, fallback })
    );
    let (_, marks) = crate::common::read_file(&next);
    assert_eq!(
        marks,
        ["log.passed_over", "project.mark"],
        "the log begins with the warning"
    );
}

#[test]
fn a_project_of_an_older_format_is_left_to_the_build_that_began_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let before = of_an_older_build(&path);
    assert_eq!(
        ProjectFile::read_state(&path).unwrap().runs.len(),
        1,
        "this build reads it"
    );
    let next = root.path().join("app_1");
    for runs in 1..=2 {
        let logging = app(&path).start().unwrap();
        assert_eq!(logging.path(), Some(next.as_path()));
        assert_eq!(logging.passed_over().len(), 1, "{:?}", logging.passed_over());
        let passed = logging.passed_over().first().unwrap();
        assert!(
            matches!(&passed.why, PassedWhy::OtherFormat { krate: "eventfull_core", project, writes }
                if project.to_string() == "w4.15" && Some(*writes) == eventfull_core::type_ref("").wire),
            "{passed:?}"
        );
        logging.finish().unwrap();
        assert_eq!(
            ProjectFile::read_state(&next).unwrap().runs.len(),
            runs,
            "its own is gone on in"
        );
        assert_eq!(files(&path), before, "not a byte is added");
    }
}

#[test]
fn a_start_goes_on_in_a_project_of_its_own_format_and_passes_none_over() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    for _ in 0..2 {
        let logging = app(&path).start().unwrap();
        assert_eq!(logging.path(), Some(path.as_path()));
        assert!(logging.passed_over().is_empty(), "{:?}", logging.passed_over());
        logging.finish().unwrap();
    }
    let held = hold(&path);
    let logging = app(&path).start().unwrap();
    assert!(logging.passed_over().is_empty(), "a held project is no failure");
    logging.finish().unwrap();
    held.close().unwrap();
}

/// Projects that cannot be read take nothing off the number of those other processes may hold, but have a bound.
#[test]
fn a_start_says_which_projects_it_passed_over_when_none_opens() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    std::fs::write(&path, b"").unwrap();
    let held = hold(&root.path().join("app_1"));
    let max = std::num::NonZeroU16::MIN;
    let refused = app(&path).instances_max(max).start();
    assert!(
        matches!(&refused, Err(logweaver::StartError::NoneOpened { held: 1, passed })
            if passed.iter().map(|p| &p.path).eq([&path])),
        "{refused:?}"
    );
    held.close().unwrap();
    app(&path).instances_max(max).start().unwrap().finish().unwrap();

    for n in 1..100 {
        let file = root.path().join(format!("all_{n}"));
        std::fs::write(file, b"").unwrap();
    }
    std::fs::write(root.path().join("all"), b"").unwrap();
    let refused = app(&root.path().join("all")).start();
    assert!(
        matches!(&refused, Err(logweaver::StartError::NoneOpened { held: 0, passed }) if passed.len() < 100),
        "{refused:?}"
    );
}

#[test]
fn an_error_of_the_disk_is_no_reason_to_take_the_next_project() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("file");
    std::fs::write(&file, b"").unwrap();
    // no folder can be made under a file
    let refused = app(&file.join("app")).start();
    assert!(matches!(refused, Err(logweaver::StartError::Store(_))), "{refused:?}");

    // a project its user may not write
    let path = root.path().join("app");
    app(&path).start().unwrap().finish().unwrap();
    let (piece, _) = files(&path).pop().unwrap();
    std::fs::set_permissions(piece, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    let refused = app(&path).start();
    assert!(matches!(refused, Err(logweaver::StartError::Store(_))), "{refused:?}");
}

/// The child: starts logging into the project `ROLE` names, prints the project taken, marks and drains, and waits
/// for its stdin to close or for a kill.
#[test]
#[ignore = "the child of the project tests; does nothing when run alone"]
fn project_child() {
    let Some(path) = std::env::var_os(ROLE) else { return };
    let logging = app(Path::new(&path)).start().unwrap();
    info!("child.mark");
    println!("taken {}", logging.path().unwrap().display());
    // the drain wrote the mark once the parent's trim is answered: one drain later
    logging.trim().unwrap();
    println!("ready");
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
        line.clear();
    }
    logging.finish().unwrap();
}

/// Runs this binary's `project_child` on `path` and waits until it logs: the project it took.
fn spawn_child(path: &Path) -> (Child, PathBuf, Lines) {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "project::project_child",
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for (k, _) in std::env::vars_os() {
        if k.to_str()
            .is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST") || k.starts_with("LOGWEAVER"))
        {
            cmd.env_remove(k);
        }
    }
    cmd.env(ROLE, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut taken = None;
    for line in lines.by_ref() {
        let line = line.unwrap();
        if let Some((_, path)) = line.split_once("taken ") {
            taken = Some(PathBuf::from(path));
        }
        if line.ends_with("ready") {
            break;
        }
    }
    (child, taken.unwrap(), lines)
}

/// The child's stdout: read to its end, or the child fails writing its result into a closed pipe.
type Lines = std::io::Lines<BufReader<std::process::ChildStdout>>;

#[test]
fn a_second_process_takes_the_next_free_project() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let logging: Logging = app(&path).start().unwrap();
    let (mut child, taken, lines) = spawn_child(&path);
    assert_eq!(taken, root.path().join("app_1"), "the first project is held here");
    drop(child.stdin.take());
    lines.for_each(drop);
    assert!(child.wait().unwrap().success());
    logging.finish().unwrap();
    let state = ProjectFile::read_state(&taken).unwrap();
    assert!(state.runs.values().all(|r| r.is_closed()), "the child closed its run");
}

/// A kill -9 leaves the run unclosed; a start the same day opens the project, recovers that run and begins its own
/// in the same piece. SIGKILL leaves no core dump.
#[test]
fn a_restart_after_a_kill_the_same_day_recovers_the_project() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("app");
    let (mut child, taken, _lines) = spawn_child(&path);
    assert_eq!(taken, path);
    child.kill().unwrap();
    child.wait().unwrap();

    let logging = app(&path).start().unwrap();
    assert_eq!(logging.path(), Some(path.as_path()), "the lock went with the process");
    assert_eq!(logging.run_before(), Some(RunBefore::Cut), "it was killed");
    info!("restart.mark");
    logging.finish().unwrap();
    let state = ProjectFile::read_state(&path).unwrap();
    let runs: Vec<_> = state.runs.values().collect();
    assert_eq!(runs.len(), 2, "the killed run and the restart's");
    assert!(
        runs.iter().all(|r| r.is_closed()),
        "the killed run recovered, the restart's closed"
    );
    let aborted = runs.iter().filter(|r| r.ended_aborted()).count();
    assert_eq!(
        aborted, 1,
        "the killed run ended in a recovery, the restart's in a close"
    );
    let pieces = pieces(&path);
    assert_eq!(pieces.len(), 1, "the same day, the same piece: {pieces:?}");
}
