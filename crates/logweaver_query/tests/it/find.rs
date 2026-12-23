//! Logs found under a root: several units, one being written, one damaged.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use logweaver::{Producer, Setup};
use logweaver_answer::{About, Gap, RunEnd, Sight, Utc, Window};
use logweaver_marks::{Filter, Level, info};
use logweaver_query::ends::ends as ends_of;
use logweaver_query::filter;
use logweaver_query::find::{Found, Log, RunAt, find, projects};

/// The project a child writes.
const PROJECT: &str = "FIND_TEST_PROJECT";
const HOST: &str = "north";
/// From the epoch on: before any log of a test begins.
const EVER: Window = Window {
    from: Utc(0),
    to: Utc(i64::MAX),
};

/// How long a child's records may take to reach its files, on a busy PC too.
const WRITTEN_WITHIN: Duration = Duration::from_secs(30);

/// A child process that logs into a project until it is ended or killed.
pub(crate) struct Writing {
    child: Child,
    /// The project it writes, `ROOT/UNIT/log`.
    project: PathBuf,
    /// Read to its end: a child that prints into a closed pipe fails.
    lines: std::io::Lines<BufReader<ChildStdout>>,
}

impl Writing {
    /// Runs the ignored test `test` of this binary with `project` in `variable`, and waits until it
    /// has logged. Its files may lack the records still: [`Self::wait_written`].
    pub(crate) fn start(test: &str, variable: &str, project: &Path) -> Self {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.args([test, "--exact", "--ignored", "--nocapture", "--test-threads=1"]);
        for (name, _) in std::env::vars_os() {
            let of_the_build = |name: &str| ["CARGO", "NEXTEST", "LOGWEAVER"].iter().any(|p| name.starts_with(p));
            if name.to_str().is_some_and(of_the_build) {
                command.env_remove(name);
            }
        }
        command
            .env(variable, project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut child = command.stderr(Stdio::null()).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let is_ready = lines.by_ref().any(|line| line.unwrap().ends_with("ready"));
        assert!(is_ready, "the child ended before it logged");
        Self {
            child,
            project: project.to_owned(),
            lines,
        }
    }

    /// Waits until the files hold `records` records of the child's run: the writer's live log reaches them a moment
    /// after the drain.
    pub(crate) fn wait_written(&self, records: u64) {
        let root = self.project.ancestors().nth(2).unwrap();
        let asked = Instant::now();
        loop {
            let found = found(root, EVER);
            let log = found.logs.iter().find(|log| log.path == self.project);
            let runs = log.map(|log| ends_of(HOST, log, Sight::Plain).0).unwrap_or_default();
            let threads = runs.last().map(|run| run.threads.as_slice()).unwrap_or_default();
            let written: u64 = threads.iter().map(|used| used.records.get()).sum();
            if written >= records {
                return;
            }
            assert!(
                asked.elapsed() < WRITTEN_WITHIN,
                "{written} of {records} records in the files: {found:?}"
            );
            std::thread::yield_now();
        }
    }

    /// Lets the child finish its log.
    pub(crate) fn finish(mut self) {
        drop(self.child.stdin.take());
        self.lines.for_each(drop);
        assert!(self.child.wait().unwrap().success(), "the child finished its log");
    }

    /// Kills the child by SIGKILL, which leaves no core dump.
    pub(crate) fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }
}

/// Prints that the child has logged, and waits for its stdin to close or for a kill.
pub(crate) fn ready_until_closed() {
    println!("ready");
    let mut line = String::new();
    while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
        line.clear();
    }
}

#[test]
#[ignore = "the child of the find tests; does nothing when run alone"]
fn find_child() {
    let Some(project) = std::env::var_os(PROJECT) else {
        return;
    };
    let producer = Producer::new("app", "app_package", "1.2.3");
    let setup = Setup::new(PathBuf::from(project), producer).filter(Filter::up_to(Level::Info));
    let logging = setup.start().unwrap();
    info!("child.mark");
    // Answered after a drain, which writes the mark
    logging.trim().unwrap();
    ready_until_closed();
    logging.finish().unwrap();
}

/// A child logging into the project `unit`/`project` under `root`.
fn writing(root: &Path, unit: &str, project: &str) -> Writing {
    let folder = root.join(unit);
    std::fs::create_dir_all(&folder).unwrap();
    Writing::start("find::find_child", PROJECT, &folder.join(project))
}

fn found_of(root: &Path, window: Window, about: &About) -> Found {
    find(&[root.to_owned()], HOST, window, &filter::Filter::new(about))
}

fn found(root: &Path, window: Window) -> Found {
    found_of(root, window, &About::default())
}

/// The one log of `found`.
fn only(found: &Found) -> &Log {
    assert_eq!(found.logs.len(), 1, "{found:?}");
    found.logs.first().unwrap()
}

/// The log of `found` in the project folder `project`.
fn only_of<'a>(found: &'a Found, project: &str) -> &'a Log {
    let mut logs = found.logs.iter().filter(|log| log.path.ends_with(project));
    logs.next().unwrap()
}

fn only_run(found: &Found) -> &RunAt {
    let log = only(found);
    assert_eq!(log.runs.len(), 1, "{log:?}");
    log.runs.first().unwrap()
}

fn units(found: &Found) -> Vec<&str> {
    found.logs.iter().map(|log| log.unit.as_str()).collect()
}

fn ends(log: &Log) -> Vec<RunEnd> {
    log.runs.iter().map(|run| run.end).collect()
}

/// The gaps other than where a log begins.
fn failures(found: &Found) -> Vec<&Gap> {
    let failures = found.gaps.iter().filter(|gap| !matches!(gap, Gap::BeginsLater { .. }));
    failures.collect()
}

/// Appends 100 bytes that are no block to the newest file of `project`, as a crash of the PC leaves them; its path.
fn tear(project: &Path) -> PathBuf {
    let (path, _) = files(project).pop().unwrap();
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&[0x5a; 100]).unwrap();
    path
}

/// The gap of the bytes [`tear`] left at the end of `path`.
fn torn(path: &Path) -> Gap {
    Gap::Unreadable {
        what: path.display().to_string(),
        why: "100 bytes at its end do not read".to_owned(),
    }
}

/// The names and bytes of the files in `folder`.
fn files(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let entries = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    let mut files: Vec<_> = entries
        .map(|path| (path.clone(), std::fs::read(&path).unwrap()))
        .collect();
    files.sort();
    files
}

#[test]
fn a_run_ended_in_order_is_finished_and_the_read_changes_no_file() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let project = root.path().join("backupd/log");
    let before = files(&project);

    let all = found(root.path(), EVER);
    let log = only(&all);
    assert_eq!((log.unit.as_str(), &log.path), ("backupd", &project));
    let run = only_run(&all);
    assert_eq!(run.end, RunEnd::Finished);
    assert!(run.version.starts_with("1.2.3"), "{}", run.version);
    assert!(run.last.is_some(), "it holds a record");
    assert!(log.begins.is_some_and(|at| at <= run.started), "the log begins with it");
    assert_eq!(failures(&all), Vec::<&Gap>::new());
    assert!(before == files(&project), "a read changes nothing");
}

#[test]
fn a_run_is_found_only_by_a_window_it_touches() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let started = only_run(&found(root.path(), EVER)).started;
    let window = |from: i64, to: i64| Window {
        from: Utc(from),
        to: Utc(to),
    };

    let before = found(root.path(), window(0, started.0));
    assert!(before.logs.is_empty(), "a window ends before its end: {before:?}");
    let at_start = found(root.path(), window(started.0, started.0 + 1));
    assert_eq!(units(&at_start), ["backupd"]);
    // Fifty minutes are less than the slack given to file times, so its pieces are read
    let after = found(root.path(), window(started.0 + 3_000_000_000_000, i64::MAX));
    assert!(after.logs.is_empty(), "it ended before: {after:?}");
    let long_after = found(root.path(), window(i64::MAX - 1, i64::MAX));
    assert!(
        long_after.logs.is_empty() && long_after.gaps.is_empty(),
        "{long_after:?}"
    );
}

#[test]
fn a_log_that_begins_after_the_window_does_says_so() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let all = found(root.path(), EVER);
    let begins = only(&all).begins.unwrap();
    assert_eq!(all.gaps.len(), 1, "{:?}", all.gaps);
    let is_named = |gap: &Gap| {
        matches!(gap, Gap::BeginsLater { place, at }
            if place.host == HOST && place.unit == "backupd" && place.run.is_empty() && *at == begins)
    };
    assert!(all.gaps.iter().all(is_named), "{:?}", all.gaps);

    let within = Window {
        from: begins,
        to: Utc(i64::MAX),
    };
    assert_eq!(found(root.path(), within).gaps, [], "it holds all of the window");
}

#[test]
fn a_program_begins_with_the_oldest_of_its_folders() {
    let root = tempfile::tempdir().unwrap();
    let first = writing(root.path(), "backupd", "log");
    // The first project is held, so this one takes the next
    writing(root.path(), "backupd", "log").finish();
    first.finish();
    let all = found(root.path(), EVER);
    let begins: Vec<_> = all.logs.iter().map(|log| log.begins.unwrap()).collect();
    let (oldest, newest) = (begins.iter().min().unwrap(), begins.iter().max().unwrap());
    assert!(begins.len() == 2 && oldest < newest, "{begins:?}");
    let said: Vec<_> = all
        .gaps
        .iter()
        .map(|gap| matches!(gap, Gap::BeginsLater { at, .. } if at == oldest))
        .collect();
    assert_eq!(said, [true], "once for the program: {:?}", all.gaps);

    let between = Window {
        from: *oldest,
        to: Utc(i64::MAX),
    };
    let held = found(root.path(), between);
    assert_eq!(held.logs.len(), 2);
    assert_eq!(
        held.gaps,
        [],
        "its first folder holds the window, whatever the second does"
    );
}

#[test]
fn a_program_with_a_folder_too_old_to_read_does_not_begin_later() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    writing(root.path(), "backupd", "log-east").finish();
    let begins = only_of(&found(root.path(), EVER), "log-east").begins.unwrap();
    // Three hours before the window, by the log's own time
    let since_epoch = Duration::from_nanos(u64::try_from(begins.0 - 3 * 3_600_000_000_000).unwrap());
    let long_ago = std::time::UNIX_EPOCH.checked_add(since_epoch).unwrap();
    for (path, _) in files(&root.path().join("backupd/log")) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(long_ago).unwrap();
    }
    let recent = Window {
        from: Utc(begins.0 - 1),
        to: Utc(i64::MAX),
    };
    let asked = found(root.path(), recent);
    assert_eq!(asked.logs.len(), 1, "the old folder is not read: {asked:?}");
    assert_eq!(asked.gaps, []);
}

#[cfg(unix)]
#[test]
fn a_link_that_leads_to_itself_is_a_gap_and_the_others_are_found() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let link = root.path().join("mailer");
    std::os::unix::fs::symlink(&link, &link).unwrap();
    let all = found(root.path(), EVER);
    assert_eq!(units(&all), ["backupd"]);
    let failures = failures(&all);
    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        matches!(failures.first(), Some(Gap::Unreadable { what, .. }) if *what == link.display().to_string()),
        "{failures:?}"
    );
    assert_eq!(projects(root.path()).unwrap().len(), 1, "the listing leaves it out");
}

#[test]
fn a_killed_run_is_killed_before_and_after_the_next_start_closes_it() {
    let root = tempfile::tempdir().unwrap();
    let mailer = writing(root.path(), "mailer", "log");
    mailer.wait_written(1);
    mailer.kill();
    let killed = found(root.path(), EVER);
    let run = only_run(&killed);
    assert_eq!(run.end, RunEnd::Killed);
    assert!(run.last.is_some(), "what it wrote before the kill is kept");

    writing(root.path(), "mailer", "log").finish();
    let both = found(root.path(), EVER);
    let log = only(&both);
    assert_eq!(ends(log), [RunEnd::Killed, RunEnd::Finished]);
    let first = log.runs.first().unwrap();
    assert_eq!((first.id, first.started), (run.id, run.started), "the oldest is first");
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "only Linux tells a run still written")]
fn a_run_still_written_is_running_until_its_process_is_gone() {
    let root = tempfile::tempdir().unwrap();
    let mailer = writing(root.path(), "mailer", "log");
    mailer.wait_written(1);
    let running = found(root.path(), EVER);
    let run = only_run(&running);
    assert_eq!(run.end, RunEnd::Running, "{running:?}");
    assert_eq!(failures(&running), Vec::<&Gap>::new(), "a live log is no gap");
    let last = run.last.unwrap();

    // It is silent since, and may log at any time
    let later = Window {
        from: Utc(last.0 + 1_000_000_000),
        to: Utc(i64::MAX),
    };
    assert_eq!(only_run(&found(root.path(), later)).end, RunEnd::Running);

    mailer.kill();
    assert_eq!(only_run(&found(root.path(), EVER)).end, RunEnd::Killed);
}

#[test]
fn a_second_process_and_an_instance_have_logs_of_their_own() {
    let root = tempfile::tempdir().unwrap();
    let first = writing(root.path(), "mailer", "log");
    // The first project is held, so this one takes the next
    writing(root.path(), "mailer", "log").finish();
    first.finish();
    writing(root.path(), "mailer", "log-east").finish();
    // Begun once `log` was full
    writing(root.path(), "mailer", "log+1").finish();
    writing(root.path(), "backupd", "log").finish();
    // Not projects: another folder, a folder without pieces, a file
    std::fs::create_dir_all(root.path().join("mailer/logs")).unwrap();
    std::fs::create_dir_all(root.path().join("viewer/log")).unwrap();
    std::fs::write(root.path().join("notes.txt"), "text").unwrap();

    let all = found(root.path(), EVER);
    let paths: Vec<_> = all.logs.iter().map(|log| log.path.clone()).collect();
    let mut expected = [
        "backupd/log",
        "mailer/log",
        "mailer/log+1",
        "mailer/log-east",
        "mailer/log_1",
    ]
    .map(|p| root.path().join(p));
    expected.sort();
    assert_eq!(paths, expected);
    assert_eq!(failures(&all), Vec::<&Gap>::new(), "an empty folder is no gap");

    let listed: Vec<_> = projects(root.path())
        .unwrap()
        .into_iter()
        .map(|(_, path)| path)
        .collect();
    assert_eq!(listed.len(), 6, "the folder without pieces is listed too: {listed:?}");
}

#[test]
fn a_unit_not_asked_about_is_left_out() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    std::fs::create_dir_all(root.path().join("mailer/log")).unwrap();
    std::fs::write(root.path().join("mailer/log/00000000.wwt"), "no tape").unwrap();
    let about = About {
        units: vec!["backupd".to_owned()],
        ..About::default()
    };
    let asked = found_of(root.path(), EVER, &about);
    assert_eq!(units(&asked), ["backupd"]);
    assert_eq!(failures(&asked), Vec::<&Gap>::new(), "nor is its damage named");
}

#[test]
fn a_damaged_log_is_a_gap_and_the_others_are_found() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let damaged = root.path().join("mailer/log");
    std::fs::create_dir_all(&damaged).unwrap();
    std::fs::write(damaged.join("00000000.wwt"), [0x5a; 9000]).unwrap();

    let all = found(root.path(), EVER);
    assert_eq!(units(&all), ["backupd"]);
    let failures = failures(&all);
    assert!(!failures.is_empty(), "the damage is named");
    for gap in failures {
        assert!(
            matches!(gap, Gap::Unreadable { what, why } if what.starts_with(damaged.to_str().unwrap()) && !why.is_empty()),
            "{gap:?}"
        );
    }
}

#[test]
fn a_torn_end_is_a_gap_and_what_reads_is_kept() {
    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    assert!(failures(&found(root.path(), EVER)).is_empty(), "a whole log has no gap");
    let path = tear(&root.path().join("backupd/log"));
    let all = found(root.path(), EVER);
    assert_eq!(units(&all), ["backupd"]);
    assert!(only_run(&all).last.is_some());
    assert_eq!(failures(&all), [&torn(&path)]);
}

#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "only Linux tells a run still written")]
fn a_killed_runs_torn_end_is_a_gap_and_a_written_ones_is_not() {
    let root = tempfile::tempdir().unwrap();
    let mailer = writing(root.path(), "mailer", "log");
    mailer.wait_written(1);
    tear(&root.path().join("mailer/log"));
    let running = found(root.path(), EVER);
    assert_eq!(only_run(&running).end, RunEnd::Running);
    assert!(
        failures(&running).is_empty(),
        "its end may be a write under way: {running:?}"
    );
    mailer.kill();

    let backupd = writing(root.path(), "backupd", "log");
    backupd.wait_written(1);
    backupd.kill();
    let path = tear(&root.path().join("backupd/log"));
    let killed = found(root.path(), EVER);
    assert!(killed.gaps.contains(&torn(&path)), "{killed:?}");
}

#[test]
fn a_root_that_does_not_exist_is_no_gap() {
    let root = tempfile::tempdir().unwrap();
    let missing = root.path().join("none");
    let nothing = found(&missing, EVER);
    assert!(nothing.logs.is_empty() && nothing.gaps.is_empty(), "{nothing:?}");
    assert!(projects(&missing).is_err(), "it cannot be listed");

    writing(root.path(), "backupd", "log").finish();
    let roots = [missing, root.path().to_owned()];
    let both = find(&roots, HOST, EVER, &filter::Filter::new(&About::default()));
    assert_eq!(units(&both), ["backupd"], "the next root is looked at");
}

#[cfg(unix)]
#[test]
fn a_folder_without_the_right_is_a_gap_and_the_others_are_found() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    writing(root.path(), "backupd", "log").finish();
    let closed = root.path().join("mailer");
    std::fs::create_dir(&closed).unwrap();
    let mode = |mode| std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).unwrap();
    mode(0o000);
    if std::fs::read_dir(&closed).is_ok() {
        mode(0o700);
        println!("skipped: root reads a folder without rights");
        return;
    }
    let all = found(root.path(), EVER);
    mode(0o700);
    assert_eq!(units(&all), ["backupd"]);
    let expected = Gap::NoRight {
        what: closed.to_str().unwrap().to_owned(),
        right: "read access".to_owned(),
    };
    assert_eq!(failures(&all), [&expected]);
}
