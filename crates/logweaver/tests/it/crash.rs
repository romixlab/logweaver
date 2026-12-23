//! What a crash of the process loses: a child writes into a project file and is killed (SIGKILL, no core dump).

use std::io::{BufRead, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::{LiveClock, LiveLog, ProjectFile, ProjectOptions, ReadMode, RunFile, RunOptions, RunReader};
use exact_units::Millis;
use logweaver::{Settings, Writer};
use logweaver_marks::{AsyncSpan, Drain, Filter, Level, async_span, end_span, event, set_filter};

use logweaver_testkit::file::folder_holds;
use logweaver_testkit::run::record;

use crate::async_spans::open_items;
use crate::common::{dimension, options};
use crate::privacy::{KEPT, SECRET, password_rule, set_secrets_by_hand};

const ROLE: &str = "LOGWEAVER_TEST_CRASH_PROJECT";

/// The live log's latency in the child, on a clock the parent moves.
const LATENCY: Duration = Duration::from_secs(1);

/// The child: writes into the project file `ROLE` names, as its stdin says, and answers each line.
#[test]
#[ignore = "the child of the crash test; does nothing when run alone"]
fn writer_child() {
    let Some(path) = std::env::var_os(ROLE) else { return };
    set_filter(Filter::up_to(Level::Trace));
    let live = Arc::new(AtomicU64::new(0));
    let options = RunOptions {
        live_log: Some(LiveLog {
            latency: LATENCY,
            clock: LiveClock::Manual(Arc::clone(&live)),
        }),
        ..options()
    };
    let run = RunFile::create(Path::new(&path), ProjectOptions::deterministic(), &record(), options).unwrap();
    let settings = Settings {
        seal_every: Millis::new(3_600_000),
        ..Settings::default()
    };
    let mut writer = Writer::new(run, settings).unwrap().privacy(password_rule());
    writer.seal().unwrap();
    let mut drain = Drain::new();
    let mut waiting: Vec<AsyncSpan> = Vec::new();
    let mut out = std::io::stdout().lock();
    writeln!(out, "ready").unwrap();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        match command(&line).unwrap() {
            Command::Mark(marks) => {
                for n in marks {
                    event!("crash.mark", n: u64 = n);
                }
            }
            Command::Open => waiting.push(async_span!("crash.call", outcome: str = _)),
            Command::Secrets => waiting.push(set_secrets_by_hand()),
            Command::End => end_span!(waiting.remove(0), outcome = "done"),
            Command::Drain => drain.drain(&mut writer),
            Command::Seal => writer.seal().unwrap(),
            Command::Later => {
                let latency = u64::try_from(LATENCY.as_nanos()).unwrap();
                live.fetch_add(latency.checked_mul(2).unwrap(), Ordering::Release);
            }
        }
        writeln!(out, "done {line}").unwrap();
    }
}

/// What the parent asks of the child.
enum Command {
    /// Marks an instant for each number.
    Mark(std::ops::Range<u64>),
    /// Opens an async span and keeps it.
    Open,
    /// Sets secret fields by hand and keeps the async span that holds one.
    Secrets,
    /// Ends the first async span kept.
    End,
    Drain,
    Seal,
    /// Moves the live log's clock past its latency: the next drain logs the open chunks.
    Later,
}

fn command(line: &str) -> Option<Command> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words[..] {
        ["mark", from, to] => Some(Command::Mark(from.parse().ok()?..to.parse().ok()?)),
        ["open"] => Some(Command::Open),
        ["secrets"] => Some(Command::Secrets),
        ["end"] => Some(Command::End),
        ["drain"] => Some(Command::Drain),
        ["seal"] => Some(Command::Seal),
        ["later"] => Some(Command::Later),
        _ => None,
    }
}

type Lines = std::io::Lines<std::io::BufReader<std::process::ChildStdout>>;

/// Runs this test binary's `writer_child` on `path`, without the build's environment.
fn spawn_child(path: &Path) -> (Child, ChildStdin, Lines) {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "crash::writer_child",
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for (k, _) in std::env::vars_os() {
        if k.to_str()
            .is_some_and(|k| k.starts_with("CARGO") || k.starts_with("NEXTEST"))
        {
            cmd.env_remove(k);
        }
    }
    cmd.env(ROLE, path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().unwrap();
    let stdin = child.stdin.take().unwrap();
    let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
    wait_for(&mut lines, "ready");
    (child, stdin, lines)
}

fn wait_for(lines: &mut Lines, want: &str) {
    loop {
        let line = lines.next().unwrap().unwrap();
        if line.ends_with(want) {
            return;
        }
    }
}

fn send(stdin: &mut ChildStdin, lines: &mut Lines, line: &str) {
    writeln!(stdin, "{line}").unwrap();
    wait_for(lines, &format!("done {line}"));
}

/// Sealed records survive; drained ones survive past the sealed chunks once the live log wrote them, at the first
/// drain past its latency; undrained ones are lost.
#[test]
fn a_killed_process_loses_only_its_undrained_records() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("crash.eventfull");
    let (mut child, mut stdin, mut lines) = spawn_child(&path);
    for line in [
        "mark 0 5",
        "drain",
        "seal",
        "mark 5 8",
        "drain",
        "later",
        "drain",
        "mark 8 10",
    ] {
        send(&mut stdin, &mut lines, line);
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let state = ProjectFile::read_state(&path).unwrap();
    let run = *state.runs.keys().next().unwrap();
    let r = RunReader::open(&path, run, ReadMode::Prefix).unwrap();
    let lanes: Vec<_> = r
        .events
        .tracks()
        .filter(|(_, def)| def.is_some_and(|d| dimension(d, logweaver::tracks::THREAD).is_some()))
        .map(|(id, _)| id)
        .collect();
    assert_eq!(lanes.len(), 1, "the child's one lane");
    let lane = *lanes.first().unwrap();
    let sealed = r.events.items(lane, None).unwrap().items.len();
    assert_eq!(sealed, 5, "the sealed records");
    let logged = r.events.unsealed(lane).map_or(0, |(first, open)| {
        assert_eq!(first, 5, "the log goes on where the sealed chunks end");
        open.starts.len()
    });
    assert_eq!(
        logged, 3,
        "the drained records the live log wrote; the 2 not drained are lost"
    );
}

/// The spans open at the last seal are in force at the run's end, so a reader knows what the process was waiting for.
#[test]
fn a_killed_process_leaves_its_open_spans_listed() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("crash.eventfull");
    let (mut child, mut stdin, mut lines) = spawn_child(&path);
    for line in ["open", "open", "seal", "end", "drain", "seal"] {
        send(&mut stdin, &mut lines, line);
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let run = logweaver_testkit::file::read_file(&path).unwrap().unwrap();
    let open = open_items(run.keyed(logweaver::tracks::OPEN_SPANS));
    let seqs: Vec<u64> = open.iter().map(|o| o.mark.seq.get()).collect();
    assert_eq!(seqs, [2], "the second call, which had not ended");
    let ended = run.with_dimension(logweaver::tracks::THREAD).count();
    assert_eq!(ended, 1, "the first is on its lane");
}

/// Records on sealed chunks and in the live log, and the spans open at the last seal: none holds a secret field's value.
#[test]
fn a_killed_process_leaves_no_secret_in_its_files() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("crash.eventfull");
    let (mut child, mut stdin, mut lines) = spawn_child(&path);
    for line in ["secrets", "drain", "seal", "secrets", "drain", "later", "drain"] {
        send(&mut stdin, &mut lines, line);
    }
    child.kill().unwrap();
    child.wait().unwrap();

    let run = logweaver_testkit::file::read_file(&path).unwrap().unwrap();
    let open = open_items(run.keyed(logweaver::tracks::OPEN_SPANS));
    assert_eq!(open.len(), 1, "the span open at the seal is listed");
    assert!(
        folder_holds(root.path(), KEPT.as_bytes()).unwrap(),
        "the search finds what is kept"
    );
    assert!(
        !folder_holds(root.path(), SECRET.as_bytes()).unwrap(),
        "no file holds it"
    );
}
