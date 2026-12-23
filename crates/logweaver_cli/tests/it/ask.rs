//! Questions asked of logs in a scratch folder: text, JSON lines, arguments that do not parse.

use std::path::Path;
use std::process::{Command, Output, Stdio};

use logweaver_marks::{error, info, span, warn};
use serde_json::Value;

/// The project folder a child writes its run into.
const PROJECT: &str = "ASK_TEST_PROJECT";

/// Removes what the build and the PC's own session put into the environment and what would change an answer.
fn clean(cmd: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        let outside = name.to_str().is_some_and(|name| {
            ["CARGO", "NEXTEST", "LOGWEAVER"]
                .iter()
                .any(|own| name.starts_with(own))
                || name == logweaver_marks::trace::TRACEPARENT_ENV
        });
        if outside {
            cmd.env_remove(name);
        }
    }
    cmd.env("TZ", "UTC").env("NO_COLOR", "1").stdin(Stdio::null())
}

#[test]
#[ignore = "a child process of the tests below"]
fn ask_child() {
    let path = std::env::var(PROJECT).unwrap();
    let logging = logweaver::setup!(&path).start().unwrap();
    info!("started");
    {
        let _send = span!("send");
        warn!("disk nearly full", free: u64 = 3);
    }
    info!("odd \u{1b}[2J name");
    error!("upload of {path} failed", path: str = "letters.tar", job: u64 = 42);
    logging.finish().unwrap();
}

/// A root with a run of `backupd`, written by a child process.
fn root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("backupd").join("log");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap());
    child.args(["ask::ask_child", "--exact", "--ignored", "--test-threads=1"]);
    let status = clean(&mut child)
        .env(PROJECT, &project)
        .env(logweaver_marks::FILTER_ENV, "info")
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    root
}

/// The command asked about the logs under `root` alone.
fn ask(root: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_logweaver"));
    cmd.args(args).arg("--no-journal").arg("--root").arg(root);
    clean(&mut cmd).output().unwrap()
}

fn text(root: &Path, args: &[&str]) -> String {
    let out = ask(root, args);
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{args:?}: {errors}");
    String::from_utf8(out.stdout).unwrap()
}

/// The items of `list` in the JSON answer to `args`.
fn items(root: &Path, args: &[&str], list: &str) -> Vec<Value> {
    let args: Vec<&str> = args.iter().copied().chain(["--json"]).collect();
    let objects = text(root, &args);
    let objects = objects.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    let objects: Vec<Value> = objects.collect();
    assert_eq!(objects.first().unwrap().get("list").unwrap(), "answer");
    let of_list = objects.into_iter().filter(|o| o.get("list").unwrap() == list);
    of_list.collect()
}

#[test]
fn why_says_what_failed_and_that_the_logs_do_not_say_why() {
    let root = root();
    let text = text(root.path(), &["why", "backupd"]);
    assert!(text.starts_with("backupd failed at "), "{text}");
    assert!(text.contains("upload of <text, 11 bytes> failed"), "{text}");
    assert!(text.contains("The logs do not say why."), "{text}");
    assert!(text.trim_end().ends_with("--private shows them."), "{text}");
}

#[test]
fn a_private_value_is_shown_only_when_asked_for() {
    let root = root();
    for args in [&["lines"][..], &["errors"], &["why"], &["lines", "--json"]] {
        let hidden = text(root.path(), args);
        assert!(!hidden.contains("letters.tar"), "{args:?}: {hidden}");
        let args: Vec<&str> = args.iter().copied().chain(["--private"]).collect();
        let shown = text(root.path(), &args);
        assert!(shown.contains("letters.tar"), "{args:?}: {shown}");
    }
}

#[test]
fn a_terminal_escape_in_a_message_reaches_no_terminal() {
    let root = root();
    let plain = text(root.path(), &["lines"]);
    assert!(plain.contains("odd \\u{1b}[2J name"), "{plain}");
    assert!(!plain.contains('\u{1b}'), "{plain:?}");
    let coloured = text(root.path(), &["lines", "--color", "always"]);
    assert!(!coloured.contains("\u{1b}[2J"), "{coloured:?}");
    let json = text(root.path(), &["lines", "--json"]);
    assert!(!json.contains('\u{1b}'), "{json:?}");
}

#[test]
fn lines_come_as_json_with_their_fields() {
    let root = root();
    let lines = items(root.path(), &["lines", "--level", "error"], "lines");
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = lines.first().unwrap();
    assert_eq!(line.pointer("/level").unwrap(), "ERROR");
    assert_eq!(line.pointer("/place/unit").unwrap(), "backupd");
    let fields = line.get("fields").unwrap().as_array().unwrap();
    let job = fields.iter().find(|field| field.get("name").unwrap() == "job").unwrap();
    assert_eq!(job.pointer("/value/Value").unwrap(), "42");
}

#[test]
fn the_lanes_of_a_copied_folder_are_listed() {
    let root = root();
    let project = root.path().join("backupd").join("log");
    let shown = text(&project, &["lanes"]);
    assert!(shown.contains("of 4096 lanes used"), "{shown}");
    let runs = items(&project, &["lanes"], "runs");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = runs.first().unwrap();
    assert_eq!(run.pointer("/place/unit").unwrap(), "backupd");
    assert_eq!(run.pointer("/lanes/max").unwrap(), 4096);
    let lanes = run.pointer("/lanes/lanes").unwrap().as_array().unwrap();
    assert_eq!(run.pointer("/lanes/used").unwrap(), lanes.len());
}

#[test]
fn a_filter_and_a_limit_hold() {
    let root = root();
    assert_eq!(items(root.path(), &["lines", "--field", "job=42"], "lines").len(), 1);
    assert_eq!(items(root.path(), &["lines", "--field", "job=43"], "lines").len(), 0);
    assert_eq!(items(root.path(), &["lines", "mailer"], "lines").len(), 0);
    let cut = text(root.path(), &["lines", "--max", "1"]);
    assert!(cut.contains("--all shows more."), "{cut}");
    assert!(
        !text(root.path(), &["lines", "--all"]).contains("--all"),
        "nothing is cut"
    );
}

#[test]
fn runs_and_slow_requests_are_found() {
    let root = root();
    let runs = text(root.path(), &["runs"]);
    assert!(runs.starts_with("1 run from ") && runs.contains("finished"), "{runs}");
    let slow = text(root.path(), &["slow"]);
    assert!(
        slow.starts_with("1 slow request from ") && slow.contains("send"),
        "{slow}"
    );
}

#[test]
fn an_empty_folder_answers_that_there_is_nothing() {
    let root = tempfile::tempdir().unwrap();
    let text = text(root.path(), &["errors"]);
    assert!(text.starts_with("No error from "), "{text}");
}

#[test]
fn arguments_that_do_not_parse_are_told() {
    let root = tempfile::tempdir().unwrap();
    let cases: [(&[&str], &str); 7] = [
        (&["lines", "--at", "soon"], "--at soon"),
        (&["lines", "--at", "19:33", "--around", "wide"], "--around wide"),
        (&["lines", "--at", "2999-01-01"], "yet to come"),
        (&["lines", "--since", "1h", "--until", "2h"], "--until"),
        (&["lines", "--level", "loud"], "loud"),
        (&["lines", "--field", "job"], "job"),
        (&["trace", "--id", "12"], "12"),
    ];
    for (args, expected) in cases {
        let out = ask(root.path(), args);
        let errors = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}: {errors}");
        assert!(out.stdout.is_empty(), "{args:?}");
        assert!(errors.contains(expected), "{args:?}: {errors}");
    }
}
