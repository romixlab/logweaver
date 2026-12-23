//! Whole faults, asked with `why`: lines of several programs and a journal, and the answer that explains them.
//!
//! Each case is a fault as it occurs on a PC that runs services: what each program logged, and what has to stand in
//! the answer. The sources are fakes; `lines.rs` and `journal.rs` test the real ones.

use exact_units::Nanos;
use logweaver_answer::{
    About, Answer, Cause, Gap, Limits, Line, Linked, Order, Pace, Question, RunEnd, RunInfo, Sight, Since, SourceKind,
    Utc, Wanted, Window,
};
use logweaver_core::Level;
use logweaver_query::ask::{Desk, ask};
use logweaver_query::fakes::{FakeSource, as_span, in_trace, line, with_field};
use logweaver_query::source::Begin;

const SECOND: i64 = 1_000_000_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The moment most cases ask about: day 30 of the logs.
const FAULT: i64 = 30 * DAY;

/// The earlier line `cause` names, if it names one.
fn earlier(cause: &Cause) -> Option<&Linked> {
    match cause {
        Cause::Earlier(line) => Some(line),
        _ => None,
    }
}

/// Ten minutes to each side of the fault.
fn around() -> Window {
    Window {
        from: Utc(FAULT - 10 * MINUTE),
        to: Utc(FAULT + 10 * MINUTE),
    }
}

fn begins(lines: &[Line]) -> Vec<Begin> {
    let mut begins: Vec<Begin> = Vec::new();
    for line in lines {
        let mut place = line.place.clone();
        place.run.clear();
        match begins.iter_mut().find(|b| b.place == place) {
            Some(begin) => begin.at = begin.at.min(line.at),
            None => begins.push(Begin { place, at: line.at }),
        }
    }
    begins
}

fn source(lines: Vec<Line>) -> FakeSource {
    let begins = begins(&lines);
    FakeSource {
        begins,
        ..FakeSource::new(lines)
    }
}

fn asked(source: &FakeSource, window: Window, wanted: Wanted, units: &[&str]) -> Answer {
    let question = Question {
        window,
        at: Some(Utc(FAULT)),
        about: About {
            units: units.iter().map(|&u| u.to_owned()).collect(),
            ..About::default()
        },
        wanted,
        limits: Limits::default(),
    };
    let desk = Desk {
        host: "north",
        sources: &[source],
        sight: Sight::Plain,
        now: Utc(FAULT + HOUR),
    };
    ask(desk, &question)
}

fn why(lines: Vec<Line>) -> Answer {
    asked(&source(lines), around(), Wanted::Why, &[])
}

/// An entry systemd wrote about `unit`.
fn systemd(at: i64, unit: &str, level: Level, message: &str, fields: &[(&str, &str)]) -> Line {
    let mut entry = line(at, unit, level, message);
    entry.place.source = SourceKind::Journal;
    entry.place.run.clear();
    entry.thread.clear();
    entry.target = "systemd".to_owned();
    fields
        .iter()
        .fold(entry, |entry, (name, value)| with_field(entry, name, value))
}

fn changed(at: i64, unit: &str, what: &str, subject: &str, from: &str, to: &str) -> Line {
    let mut record = line(at, unit, Level::Info, "changed");
    record.target = logweaver_query::changes::CHANGED_TARGET.to_owned();
    [("what", what), ("subject", subject), ("from", from), ("to", to)]
        .iter()
        .fold(record, |record, (name, value)| with_field(record, name, value))
}

fn related(answer: &Answer) -> Vec<&str> {
    let failure = answer.failures.first().unwrap();
    failure.related.iter().map(|l| l.line.message.as_str()).collect()
}

#[test]
fn a_request_unanswered_names_the_expired_token_and_who_asked() {
    let mut lines = vec![
        in_trace(
            with_field(
                line(FAULT - 3 * SECOND, "bot", Level::Info, "message taken"),
                "turn",
                "t-7",
            ),
            1,
        ),
        in_trace(
            with_field(
                line(FAULT - 2 * SECOND, "gateway", Level::Error, "login refused"),
                "cause",
                "token expired",
            ),
            1,
        ),
        in_trace(line(FAULT, "bot", Level::Error, "no answer sent"), 1),
    ];
    for n in 0..60 {
        lines.push(line(
            FAULT - 5 * MINUTE + n * SECOND,
            "bot",
            Level::Warn,
            "poll was slow",
        ));
    }
    let answer = why(lines);
    let failure = answer.failures.first().unwrap();
    assert_eq!(
        failure.line.message, "no answer sent",
        "the failure nearest to the moment asked about"
    );
    let cause = earlier(&failure.cause).unwrap();
    assert_eq!(cause.line.place.unit, "gateway");
    assert_eq!(cause.line.field("cause"), Some("token expired"));
    assert!(
        related(&answer).contains(&"message taken"),
        "the turn is shown: {:?}",
        related(&answer)
    );
    assert!(
        related(&answer).iter().filter(|m| **m == "poll was slow").count() <= 1,
        "repeats take one line at most"
    );
}

#[test]
fn a_switch_turned_off_the_day_before_stands_among_the_changes() {
    let answer = why(vec![
        changed(FAULT - DAY, "gateway", "config", "renewal", "on", "off"),
        with_field(
            line(FAULT, "gateway", Level::Error, "login expired"),
            "reason",
            "renewal is off",
        ),
    ]);
    assert_eq!(
        answer.failures.first().unwrap().cause,
        Cause::Named("renewal is off".to_owned())
    );
    let change = answer.changes.first().unwrap();
    assert_eq!((change.subject.as_str(), change.to.as_str()), ("renewal", "off"));
    assert_eq!(change.line.at, Utc(FAULT - DAY));
}

#[test]
fn a_service_that_ended_shows_its_exit_and_its_own_last_error() {
    let answer = why(vec![
        with_field(
            line(FAULT - SECOND, "bot", Level::Error, "poll refused"),
            "error",
            "conflict: another poller is running",
        ),
        systemd(
            FAULT,
            "bot",
            Level::Warn,
            "Failed with result 'exit-code'.",
            &[("unit_result", "exit-code"), ("exit_status", "78")],
        ),
    ]);
    assert!(
        answer
            .failures
            .iter()
            .any(|f| f.cause == Cause::Named("conflict: another poller is running".to_owned())),
        "the program's own error names the cause: {:?}",
        answer.failures
    );
    assert!(
        answer
            .failures
            .iter()
            .any(|f| f.line.field("exit_status") == Some("78")),
        "the exit is a failure too"
    );
    assert!(!answer.history.is_empty(), "it says since when");
}

#[test]
fn a_kill_for_memory_is_named_and_the_other_program_stands_beside() {
    let answer = why(vec![
        systemd(
            FAULT,
            "sync",
            Level::Warn,
            "Failed with result 'oom-kill'.",
            &[("unit_result", "oom-kill")],
        ),
        line(FAULT + 30 * SECOND, "hub", Level::Error, "watchdog missed"),
    ]);
    let failure = answer.failures.first().unwrap();
    assert_eq!(failure.cause, Cause::Named("oom-kill".to_owned()));
    assert!(
        answer.beside.iter().any(|b| b.place.unit == "hub"),
        "{:?}",
        answer.beside
    );
    assert!(
        !related(&answer).contains(&"watchdog missed") || !matches!(failure.cause, Cause::Earlier(_)),
        "a link by time alone is no cause"
    );
}

#[test]
fn a_refusal_shows_the_install_two_days_before() {
    let answer = why(vec![
        changed(FAULT - 2 * DAY, "installer", "install", "vm-hook", "", "0.3.0"),
        with_field(
            line(FAULT, "vm", Level::Error, "start refused"),
            "cause",
            "hook: permission denied",
        ),
    ]);
    assert_eq!(answer.changes.first().unwrap().subject, "vm-hook");
    assert_eq!(
        answer.failures.first().unwrap().cause,
        Cause::Named("hook: permission denied".to_owned())
    );
}

#[test]
fn a_service_dead_at_every_start_counts_since_the_install() {
    let mut lines = vec![changed(
        FAULT - 6 * HOUR,
        "installer",
        "install",
        "shop",
        "1.4.0",
        "1.5.0",
    )];
    for n in 0..72 {
        lines.push(with_field(
            line(
                FAULT - 6 * HOUR + MINUTE + n * 5 * MINUTE,
                "shop",
                Level::Error,
                "start failed",
            ),
            "cause",
            "missing setting `db`",
        ));
    }
    // It ran before the install, so its log is older than its first failure
    lines.push(line(FAULT - DAY, "shop", Level::Info, "started"));
    let answer = why(lines);
    let history = answer.history.first().unwrap();
    assert_eq!(history.count.get(), 72, "every failed start");
    assert_eq!(history.since, Since::Exactly(Utc(FAULT - 6 * HOUR + MINUTE)));
    assert!(matches!(history.pace, Pace::Steady(_)), "{:?}", history.pace);
    assert_eq!(answer.changes.first().unwrap().to, "1.5.0");
}

#[test]
fn a_timer_that_stopped_is_quiet() {
    let mut lines: Vec<Line> = (0..20)
        .map(|n| line(FAULT - 25 * DAY + n * DAY, "prune", Level::Info, "pruned"))
        .collect();
    lines.push(line(FAULT, "store", Level::Error, "disk full"));
    let month = Window {
        from: Utc(0),
        to: Utc(FAULT + MINUTE),
    };
    let answer = asked(&source(lines), month, Wanted::Quiet, &[]);
    let quiet = answer.quiet.first().unwrap();
    assert_eq!(quiet.place.unit, "prune");
    assert_eq!(quiet.last, Utc(FAULT - 6 * DAY));
    assert_eq!(quiet.every, Nanos::new(DAY.unsigned_abs()));
}

#[test]
fn an_import_cut_shows_the_databases_line_beside_the_clients() {
    let answer = why(vec![
        with_field(
            line(
                FAULT - 40 * SECOND,
                "database",
                Level::Warn,
                "lock held by a leftover session",
            ),
            "session",
            "s-19",
        ),
        with_field(line(FAULT, "importer", Level::Error, "import cut"), "session", "s-19"),
    ]);
    let cause = earlier(&answer.failures.first().unwrap().cause).unwrap();
    assert_eq!(cause.line.place.unit, "database");
    assert_eq!(cause.by, logweaver_answer::Link::Field("session".to_owned()));
}

#[test]
fn a_program_alive_but_deaf_shows_when_its_listener_was_last_heard() {
    let mut lines: Vec<Line> = (0..120)
        .map(|n| {
            line(
                FAULT - 2 * HOUR + n * 30 * SECOND,
                "hub",
                Level::Info,
                "listener accepts",
            )
        })
        .collect();
    // Its other threads go on
    lines.extend((0..240).map(|n| line(FAULT - 2 * HOUR + n * 30 * SECOND, "hub", Level::Info, "stats written")));
    let window = Window {
        from: Utc(FAULT - 3 * HOUR),
        to: Utc(FAULT),
    };
    let answer = asked(&source(lines), window, Wanted::Quiet, &["hub"]);
    let kinds: Vec<&str> = answer.quiet.iter().map(|q| q.kind.text.as_str()).collect();
    assert_eq!(kinds, ["listener accepts"]);
    assert_eq!(answer.quiet.first().unwrap().last, Utc(FAULT - HOUR - 30 * SECOND));
}

#[test]
fn a_request_refused_on_another_pc_shows_the_lines_of_both() {
    let mut refused = in_trace(
        with_field(
            line(FAULT - SECOND, "hub", Level::Warn, "install refused"),
            "reason",
            "scope missing",
        ),
        4,
    );
    refused.place.host = "south".to_owned();
    let answer = why(vec![
        in_trace(line(FAULT - 2 * SECOND, "hub", Level::Info, "install asked"), 4),
        refused,
        in_trace(line(FAULT, "hub", Level::Error, "install failed"), 4),
    ]);
    let failure = answer.failures.first().unwrap();
    let cause = earlier(&failure.cause).unwrap();
    assert_eq!(cause.line.place.host, "south");
    assert!(related(&answer).contains(&"install asked"));
}

#[test]
fn a_check_failing_every_quarter_hour_says_at_least_since_the_files_begin() {
    let first = FAULT - 5 * DAY;
    let lines: Vec<Line> = (0..=480)
        .map(|n| {
            with_field(
                line(first + n * 15 * MINUTE, "mailer", Level::Error, "check failed"),
                "error",
                "name not resolved",
            )
        })
        .collect();
    let answer = why(lines);
    let history = answer.history.first().unwrap();
    assert_eq!(history.since, Since::AtLeast(Utc(first)), "the log begins with it");
    assert_eq!(history.pace, Pace::Steady(Nanos::new((15 * MINUTE).unsigned_abs())));
    assert_eq!(
        answer.failures.first().unwrap().cause,
        Cause::Named("name not resolved".to_owned())
    );
}

#[test]
fn a_slow_search_parts_the_servers_time_from_the_way() {
    let ms = |n: u64| Nanos::new(n * 1_000_000);
    let search = in_trace(
        as_span(line(FAULT, "client", Level::Info, "search"), 1, ms(900), None),
        5,
    );
    let served = in_trace(
        as_span(
            line(FAULT + 300 * 1_000_000, "server", Level::Info, "serve"),
            2,
            ms(200),
            Some(1),
        ),
        5,
    );
    let answer = asked(&source(vec![search, served]), around(), Wanted::Slow, &[]);
    let slow = answer.slow.first().unwrap();
    assert_eq!(slow.line.message, "search");
    let share = |unit: &str| {
        slow.shares
            .iter()
            .find(|s| s.kind.as_ref().is_some_and(|k| k.unit == unit))
            .map(|s| s.elapsed)
    };
    assert_eq!(share("server"), Some(ms(200)));
    let way: u64 = slow
        .shares
        .iter()
        .filter(|s| s.kind.is_none())
        .map(|s| s.elapsed.get())
        .sum();
    assert_eq!(way, ms(700).get(), "the rest is the way there and back");
}

#[test]
fn a_run_that_was_killed_is_told_and_a_lost_source_is_a_gap() {
    let last = line(FAULT, "hub", Level::Info, "stats written");
    let mut hub = source(vec![last.clone()]);
    hub.runs = vec![RunInfo {
        place: last.place.clone(),
        version: "1.2.0".to_owned(),
        started: Utc(FAULT - HOUR),
        end: RunEnd::Killed,
        last: Some(last.at),
        last_lines: vec![last],
        threads: Vec::new(),
        lanes: None,
    }];
    hub.gaps = vec![Gap::NoRight {
        what: "the system journal".to_owned(),
        right: "a group that may read it".to_owned(),
    }];
    let runs = asked(&hub, around(), Wanted::Runs, &[]);
    assert_eq!(runs.runs.first().unwrap().end, RunEnd::Killed);
    let wanted = Wanted::Lines {
        order: Order::Newest,
        fold: true,
    };
    let lines = asked(&hub, around(), wanted, &[]);
    assert_eq!(lines.gaps, hub.gaps, "what could not be read is said");
}
