//! The projects of a unit whose runs are short: begun one after another, filled by processes at once, trimmed
//! together, and written on after a power failure (CAP-36).

use std::num::NonZeroU32;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime};

use eventfull_store::ProjectFile;
use exact_units::Secs;
use logweaver::files::Keep;
use logweaver::places::{Env, is_project};
use logweaver::{Producer, RunBefore, Setup, TrimError};
use logweaver_marks::{Filter, Level, info};

use crate::common::{TestNow, read_file};

const ROLE: &str = "LOGWEAVER_TEST_ROLLS_CHILD";
/// Runs a project of these tests takes.
const RUNS_MAX: u32 = 3;
const DAY: Duration = Duration::from_hours(24);

/// A setup of the unit `hook` under `state`.
fn hook(state: &Path) -> Setup {
    let env = Env {
        state_home: Some(state.into()),
        ..Env::default()
    };
    Setup::unit("hook", Producer::new("hook", "hook", "1.0.0"), &env)
        .unwrap()
        .filter(Filter::up_to(Level::Info))
        .runs_max(NonZeroU32::new(RUNS_MAX))
}

/// A run of one line by `setup`: the name of the project it took.
fn one_line(setup: Setup) -> String {
    let logging = setup.start().unwrap();
    info!("rolls.line");
    let name = logging
        .path()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    logging.finish().unwrap();
    name
}

/// The start of a new project, the one before full, still knows how the run before ended.
#[test]
fn a_start_tells_how_the_run_before_ended_across_projects() {
    let state = tempfile::tempdir().unwrap();
    let mut told = Vec::new();
    for _ in 0..=RUNS_MAX {
        let logging = hook(state.path()).start().unwrap();
        told.push(logging.run_before());
        logging.finish().unwrap();
    }
    assert_eq!(told.first(), Some(&None), "the first run has none before it");
    assert!(told.iter().skip(1).all(|t| *t == Some(RunBefore::Closed)), "{told:?}");
    assert_eq!(projects(state.path()).len(), 2, "the last run began a project");
}

/// The unit's folder under `state`.
fn folder(state: &Path) -> PathBuf {
    state.join(logweaver::places::FOLDER).join("hook")
}

/// The names of the unit's projects under `state`, sorted.
fn projects(state: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder(state))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| is_project(name))
        .collect();
    names.sort();
    names
}

/// The runs in the project `name` under `state`, all of them closed.
fn runs(state: &Path, name: &str) -> u32 {
    let read = ProjectFile::read_state(&folder(state).join(name)).unwrap();
    assert!(read.runs.values().all(|r| r.is_closed()), "{name}");
    u32::try_from(read.runs.len()).unwrap()
}

/// The piece files of the project `name` under `state`.
fn files(state: &Path, name: &str) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(folder(state).join(name)).unwrap();
    let mut files: Vec<PathBuf> = entries.map(|entry| entry.unwrap().path()).collect();
    files.retain(|path| path.extension().is_some_and(|kind| kind == "wwt"));
    files.sort();
    files
}

#[test]
fn a_full_project_is_followed_by_the_next_and_all_its_runs_read() {
    let state = tempfile::tempdir().unwrap();
    let taken: Vec<String> = (0..7).map(|_| one_line(hook(state.path()))).collect();
    assert_eq!(taken, ["log", "log", "log", "log+1", "log+1", "log+1", "log+2"]);
    for (name, held) in [("log", 3), ("log+1", 3), ("log+2", 1)] {
        assert_eq!(runs(state.path(), name), held, "{name}");
        let (_, marks) = read_file(&folder(state.path()).join(name));
        assert_eq!(marks, ["rolls.line"], "the newest run of {name}");
    }
}

#[test]
fn a_run_in_progress_keeps_its_project_and_another_gets_one_of_its_own() {
    let state = tempfile::tempdir().unwrap();
    let long = hook(state.path()).start().unwrap();
    // One process at a time logs into a run here: the others' runs are begun by a child
    for _ in 0..=RUNS_MAX {
        assert!(child(state.path()).wait().unwrap().success());
    }
    long.finish().unwrap();
    assert_eq!(projects(state.path()), ["log", "log_1", "log_1+1"]);
    assert_eq!(runs(state.path(), "log"), 1, "the long run's alone");
    assert_eq!(runs(state.path(), "log_1"), RUNS_MAX);
}

/// The child: one run of one line in the unit under the folder `ROLE` names.
#[test]
#[ignore = "the child of the roll tests; does nothing when run alone"]
fn rolls_child() {
    let Some(state) = std::env::var_os(ROLE) else { return };
    one_line(hook(Path::new(&state)));
}

/// Starts this binary's [`rolls_child`] on `state`.
fn child(state: &Path) -> Child {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["rolls::rolls_child", "--exact", "--ignored", "--test-threads=1"]);
    for (key, _) in std::env::vars_os() {
        let key_text = key.to_str().unwrap_or_default();
        if ["CARGO", "NEXTEST", "LOGWEAVER"]
            .iter()
            .any(|own| key_text.starts_with(own))
        {
            cmd.env_remove(&key);
        }
    }
    cmd.env(ROLE, state).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.spawn().unwrap()
}

#[test]
fn starts_at_once_all_get_a_project_and_none_holds_more_than_its_share() {
    let state = tempfile::tempdir().unwrap();
    // The first project lacks one run to be full
    for _ in 1..RUNS_MAX {
        one_line(hook(state.path()));
    }
    let mut begun = RUNS_MAX - 1;
    for _ in 0..4 {
        let children: Vec<Child> = (0..6).map(|_| child(state.path())).collect();
        for mut child in children {
            assert!(child.wait().unwrap().success(), "no start is refused");
            begun += 1;
        }
    }
    let held: Vec<(String, u32)> = projects(state.path())
        .into_iter()
        .map(|name| {
            let held = runs(state.path(), &name);
            (name, held)
        })
        .collect();
    assert!(held.iter().all(|(_, runs)| *runs <= RUNS_MAX), "{held:?}");
    assert_eq!(
        held.iter().map(|(_, runs)| runs).sum::<u32>(),
        begun,
        "none is lost: {held:?}"
    );
}

#[test]
fn a_trim_counts_all_projects_of_a_unit_and_opens_none_of_the_others() {
    let state = tempfile::tempdir().unwrap();
    for _ in 0..3 * RUNS_MAX {
        one_line(hook(state.path()));
    }
    assert_eq!(projects(state.path()), ["log", "log+1", "log+2"]);
    // Two are older than the keep time below. No one may open a file of the third, not to be removed: a trim that
    // tried would fail
    let now = SystemTime::now();
    for (name, days) in [("log", 40), ("log+1", 35), ("log+2", 5)] {
        for file in files(state.path(), name) {
            let opened = std::fs::File::options().write(true).open(&file).unwrap();
            opened.set_modified(now - DAY * days).unwrap();
        }
    }
    for file in files(state.path(), "log+2") {
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    std::fs::create_dir(folder(state.path()).join("log_1")).unwrap();
    std::fs::create_dir(folder(state.path()).join("notes")).unwrap();

    // The newest is full, which its open would say: the next is there already
    std::fs::create_dir(folder(state.path()).join("log+3")).unwrap();
    let logging = hook(state.path()).start().unwrap();
    assert_eq!(
        logging.path().unwrap().file_name().unwrap(),
        "log+4",
        "a folder without a piece is passed over"
    );
    assert_eq!(logging.trim_failures().get(), 0, "{:?}", logging.take_trim_failure());
    let passed: Vec<_> = logging.passed_over().iter().map(|p| p.path.clone()).collect();
    assert_eq!(passed, [folder(state.path()).join("log+3")], "and told");
    logging.finish().unwrap();
    assert_eq!(projects(state.path()), ["log+2", "log+3", "log+4", "log_1"]);
    assert!(folder(state.path()).join("notes").exists(), "no project of the unit");
}

#[test]
fn a_project_another_process_writes_is_not_removed() {
    let state = tempfile::tempdir().unwrap();
    one_line(hook(state.path()));
    let newest = files(state.path(), "log").pop().unwrap();
    let old = std::fs::File::options().write(true).open(&newest).unwrap();
    old.set_modified(SystemTime::now() - DAY * 40).unwrap();
    drop(old);
    let held = ww_tape_fs::FileSink::reopen(&newest).unwrap().unwrap();
    let logging = hook(state.path()).start().unwrap();
    assert_eq!(logging.path().unwrap().file_name().unwrap(), "log_1");
    assert_eq!(logging.trim().unwrap(), 0, "it is written");
    drop(held);
    assert_eq!(logging.trim().unwrap(), 1, "free, and forty days old");
    logging.finish().unwrap();
    assert_eq!(projects(state.path()), ["log_1"]);
}

/// A project this build cannot read may read in a newer one: its age is no reason to remove it.
#[test]
fn a_trim_leaves_an_old_project_it_cannot_read_and_names_it() {
    let state = tempfile::tempdir().unwrap();
    for _ in 0..3 * RUNS_MAX {
        one_line(hook(state.path()));
    }
    let (unread, old) = ("log", "log+1");
    let file = files(state.path(), unread).pop().unwrap();
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.iter_mut().take(64).for_each(|b| *b ^= 0xff);
    std::fs::write(&file, &bytes).unwrap();
    for name in [unread, old] {
        for file in files(state.path(), name) {
            let opened = std::fs::File::options().write(true).open(&file).unwrap();
            opened.set_modified(SystemTime::now() - DAY * 40).unwrap();
        }
    }
    // the next is begun, with a trim
    let logging = hook(state.path()).start().unwrap();
    assert_eq!(
        projects(state.path()),
        ["log", "log+2", "log+3"],
        "the old one that reads went"
    );
    assert_eq!(std::fs::read(&file).unwrap(), bytes);
    assert_eq!(logging.trim_failures().get(), 1);
    let told = logging.take_trim_failure().unwrap();
    assert!(matches!(&told, TrimError::Unread { left: 1, .. }), "{told:?}");
    let path = folder(state.path()).join(unread);
    assert!(told.to_string().contains(path.to_str().unwrap()), "{told}");
    logging.finish().unwrap();
}

/// Two builds of different formats log into one unit in turn: each goes on in its own project.
#[test]
fn a_project_of_another_format_is_left_and_the_one_before_it_gone_on_in() {
    let state = tempfile::tempdir().unwrap();
    let older = |name: &str| {
        let path = folder(state.path()).join(name);
        std::fs::create_dir_all(&path).unwrap();
        let file = path.join("00000000-2026-12-23.wwt");
        std::fs::write(&file, include_bytes!("data/project-eventfull-0.130.wwt")).unwrap();
        std::fs::read(file).unwrap()
    };
    let bytes = older("log");
    let logging = hook(state.path()).start().unwrap();
    assert_eq!(logging.path().unwrap().file_name().unwrap(), "log+1");
    assert_eq!(logging.passed_over().len(), 1);
    logging.finish().unwrap();
    older("log+2");
    assert_eq!(one_line(hook(state.path())), "log+1", "its own has room");
    assert_eq!(one_line(hook(state.path())), "log+1");
    assert_eq!(one_line(hook(state.path())), "log+3", "its own is full");
    for name in ["log", "log+2"] {
        let file = files(state.path(), name).pop().unwrap();
        assert_eq!(std::fs::read(file).unwrap(), bytes, "{name}");
    }
}

/// A start in a project of old pieces lists none of them: their files can't be read, and it says nothing.
#[test]
fn a_start_that_cuts_nothing_trims_nothing() {
    let state = tempfile::tempdir().unwrap();
    let keep = |setup: Setup| {
        setup.runs_max(None).keep(Keep {
            age_max: Some(Secs::new(86_400)),
            ..Keep::default()
        })
    };
    for day in ["2030-03-01", "2030-03-02"] {
        one_line(keep(hook(state.path())).now(TestNow::at(&format!("{day}T12:00:00Z"))));
    }
    assert_eq!(files(state.path(), "log").len(), 2);
    // The first piece is past its keep time by now, and no cut is due
    one_line(keep(hook(state.path())).now(TestNow::at("2030-03-02T23:00:00Z")));
    let logging = keep(hook(state.path()))
        .now(TestNow::at("2030-03-02T23:30:00Z"))
        .start()
        .unwrap();
    assert_eq!(files(state.path(), "log").len(), 2, "the start left the pieces");
    logging.finish().unwrap();
}

/// A power failure takes pages the disk did not hold yet. Whichever page of the last run it takes, the next start
/// logs, and the run before reads.
#[test]
fn a_page_lost_in_a_power_failure_stops_no_start() {
    const PAGE: usize = 4096;
    let state = tempfile::tempdir().unwrap();
    one_line(hook(state.path()));
    let file = files(state.path(), "log").pop().unwrap();
    // What the disk holds: the first run's pages, whole
    let held = std::fs::metadata(&file).unwrap().len();
    let held = usize::try_from(held).unwrap() / PAGE;
    one_line(hook(state.path()));
    let whole = std::fs::read(&file).unwrap();
    let pages = whole.len().div_ceil(PAGE);
    assert!(held < pages, "the second run has pages of its own");
    for lost in held + 1..pages {
        let state = tempfile::tempdir().unwrap();
        let path = folder(state.path()).join("log");
        std::fs::create_dir_all(&path).unwrap();
        let mut bytes = whole.clone();
        bytes.chunks_mut(PAGE).nth(lost).unwrap().fill(0);
        std::fs::write(path.join(file.file_name().unwrap()), bytes).unwrap();

        let taken = one_line(hook(state.path()));
        let (_, marks) = read_file(&folder(state.path()).join(&taken));
        let told: &[&str] = if taken == "log" { &[] } else { &["log.passed_over"] };
        assert_eq!(
            marks,
            [told, &["rolls.line"]].concat(),
            "page {lost} of {pages}: {taken}"
        );
        let first = ProjectFile::read_state(&path);
        assert!(
            first.is_ok_and(|s| !s.runs.is_empty()),
            "page {lost} of {pages}: the run before reads"
        );
    }
}

/// The bytes the runs of a project add stay the same however many projects lie before it.
#[test]
fn a_run_of_one_line_adds_as_much_after_a_hundred_runs_as_at_first() {
    /// What a run may add, its share of its project's first bytes included.
    const ADDED_MAX: u64 = 32 << 10;
    let state = tempfile::tempdir().unwrap();
    let per_project = logweaver::UNIT_RUNS_MAX;
    let size = |name: &String| -> u64 {
        files(state.path(), name)
            .iter()
            .map(|f| f.metadata().unwrap().len())
            .sum()
    };
    for _ in 0..7 * per_project.get() {
        one_line(hook(state.path()).runs_max(Some(per_project)));
    }
    let sizes: Vec<u64> = projects(state.path()).iter().map(size).collect();
    assert_eq!(sizes.len(), 7, "{sizes:?}");
    let (least, most) = (sizes.iter().min().unwrap(), sizes.iter().max().unwrap());
    assert!(most / u64::from(per_project.get()) <= ADDED_MAX, "{sizes:?}");
    assert!(*most <= least + least / 20, "{sizes:?}");
}
