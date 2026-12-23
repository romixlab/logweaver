//! Failures with their cause and trace; changes before them and what else failed.

use std::cell::RefCell;

use exact_units::{Count, Nanos};
use logweaver_answer::{
    About, Answer, Cause, Failure, Field, Gap, Limits, Line, Link, Linked, LostBy, Question, RunEnd, RunInfo, Shown,
    Sight, SourceKind, Utc, Wanted, Window,
};
use logweaver_core::Level;
use logweaver_query::ask::{Desk, ask};
use logweaver_query::changes::{CHANGED_TARGET, DECIDED_TARGET};
use logweaver_query::fakes::{FakeSource, as_span, in_trace, line, with_field};
use logweaver_query::journal::SYSTEMD_TARGET;
use logweaver_query::source::{Begin, Each, Scan, Source};
use logweaver_query::why::RELATED_MAX;

/// A second in the ticks of [`Utc`].
const SECOND: i64 = 1_000_000_000;
/// A day in seconds.
const DAY: i64 = 86_400;
/// The hour the questions are about.
const WINDOW: Window = Window {
    from: Utc(1_000_000 * SECOND),
    to: Utc(1_003_600 * SECOND),
};

/// The tick `seconds` after the window's start.
fn at(seconds: i64) -> i64 {
    WINDOW.from.0.saturating_add(seconds.saturating_mul(SECOND))
}

fn question(wanted: Wanted) -> Question {
    Question {
        window: WINDOW,
        at: None,
        about: About::default(),
        wanted,
        limits: Limits::default(),
    }
}

fn answer(sources: &[&FakeSource], question: &Question) -> Answer {
    let mut all: Vec<&dyn Source> = Vec::new();
    for source in sources {
        all.push(*source);
    }
    answer_of(&all, question)
}

fn answer_of(sources: &[&dyn Source], question: &Question) -> Answer {
    let desk = Desk {
        host: "north",
        sources,
        sight: Sight::Plain,
        now: WINDOW.to,
    };
    ask(desk, question)
}

/// The failures of `lines` in the window.
fn failures(lines: Vec<Line>) -> Vec<Failure> {
    answer(&[&FakeSource::new(lines)], &question(Wanted::Errors)).failures
}

fn failure<'a>(failures: &'a [Failure], message: &str) -> &'a Failure {
    failures.iter().find(|f| f.line.message == message).unwrap()
}

/// The line a failure's cause is, and its link; `None` for another cause.
fn earlier(failure: &Failure) -> Option<(&str, &Link)> {
    match &failure.cause {
        Cause::Earlier(cause) => Some((cause.line.message.as_str(), &cause.by)),
        _ => None,
    }
}

fn messages(related: &[Linked]) -> Vec<&str> {
    related.iter().map(|l| l.line.message.as_str()).collect()
}

fn systemd(seconds: i64, unit: &str, fields: &[(&str, &str)]) -> Line {
    let mut entry = line(at(seconds), unit, Level::Info, &format!("{unit}: {fields:?}"));
    entry.target = SYSTEMD_TARGET.to_owned();
    entry.place.source = SourceKind::Journal;
    entry.place.run = String::new();
    fields.iter().fold(entry, |entry, (k, v)| with_field(entry, k, v))
}

fn changed(seconds: i64, subject: &str) -> Line {
    let mut record = line(at(seconds), "installer", Level::Info, "changed");
    record.target = CHANGED_TARGET.to_owned();
    with_field(with_field(record, "what", "install"), "subject", subject)
}

/// A request of `mailer` that fails because `backupd` has no room, while `mailer` repeats a warning.
fn failed_request() -> Vec<Line> {
    let request = line(at(98), "mailer", Level::Info, "request");
    let mut lines = vec![
        in_trace(as_span(request, 1, Nanos::new(4_000_000_000), None), 1),
        in_trace(line(at(99), "backupd", Level::Debug, "asked for room"), 1),
        in_trace(line(at(100), "backupd", Level::Error, "the disk is full"), 1),
        in_trace(line(at(101), "mailer", Level::Error, "the letter was not kept"), 1),
    ];
    lines.extend((70..130).map(|s| line(at(s), "mailer", Level::Warn, "the queue is long")));
    lines
}

#[test]
fn a_failed_request_gives_its_cause_and_the_lines_of_both_processes() {
    let failures = failures(failed_request());
    assert_eq!(failures.len(), 2, "one per kind, the warnings are none");
    let failure = failure(&failures, "the letter was not kept");
    assert_eq!(earlier(failure), Some(("the disk is full", &Link::Trace)));
    assert_eq!(
        messages(&failure.related),
        ["request", "asked for room", "the disk is full"],
        "both processes at every level, by time, and no warning"
    );
}

#[test]
fn a_unit_asked_for_still_shows_the_cause_elsewhere() {
    let mut asked = question(Wanted::Errors);
    asked.about.units = vec!["mailer".to_owned()];
    let failures = answer(&[&FakeSource::new(failed_request())], &asked).failures;
    assert_eq!(failures.len(), 1, "the failures of the unit only");
    let cause = &failures.first().unwrap().cause;
    assert!(
        matches!(cause, Cause::Earlier(cause) if cause.line.place.unit == "backupd"),
        "{cause:?}"
    );
}

#[test]
fn a_trace_is_followed_over_sources_and_before_the_window() {
    let before = FakeSource::new(vec![in_trace(line(at(-600), "backupd", Level::Warn, "late"), 1)]);
    let too_old = FakeSource::new(vec![in_trace(line(at(-7200), "backupd", Level::Warn, "older"), 1)]);
    let failed = FakeSource::new(vec![in_trace(line(at(5), "mailer", Level::Error, "failed"), 1)]);
    let answer = answer(&[&failed, &before, &too_old], &question(Wanted::Errors));
    let failure = failure(&answer.failures, "failed");
    assert_eq!(messages(&failure.related), ["late"]);
    assert!(matches!(&failure.cause, Cause::Earlier(cause) if cause.line.message == "late"));
}

#[test]
fn a_shared_field_joins_where_no_trace_does() {
    let turn = |line, id| with_field(line, "turn", id);
    let failures = failures(vec![
        turn(line(at(1), "backupd", Level::Warn, "the login ended"), "9"),
        turn(line(at(2), "backupd", Level::Warn, "another turn's trouble"), "8"),
        line(at(3), "mailer", Level::Info, "near in time"),
        turn(line(at(4), "mailer", Level::Error, "no answer"), "9"),
    ]);
    let failure = failure(&failures, "no answer");
    assert_eq!(messages(&failure.related), ["the login ended"]);
    assert_eq!(failure.related.first().unwrap().by, Link::Field("turn".to_owned()));
    assert!(matches!(&failure.cause, Cause::Earlier(cause) if cause.line.message == "the login ended"));
}

#[test]
fn a_cause_on_another_trace_is_found_by_the_field_of_a_span() {
    let asks = with_field(line(at(1), "mailer", Level::Info, "asks"), "turn", "9");
    let runs = with_field(line(at(2), "backupd", Level::Info, "runs"), "turn", "9");
    let mut failed = in_trace(line(at(5), "mailer", Level::Error, "no answer"), 1);
    failed.parent = as_span(failed.clone(), 1, Nanos::new(0), None).span;
    let failures = failures(vec![
        in_trace(as_span(asks, 1, Nanos::new(9_000_000_000), None), 1),
        in_trace(as_span(runs, 2, Nanos::new(1_500_000_000), None), 2),
        in_trace(line(at(3), "backupd", Level::Warn, "the login ended"), 2),
        failed,
    ]);
    let failure = failure(&failures, "no answer");
    assert_eq!(messages(&failure.related), ["asks", "runs", "the login ended"]);
    let by = Link::Field("turn".to_owned());
    assert_eq!(
        earlier(failure),
        Some(("the login ended", &by)),
        "by what joined its trace"
    );
}

#[test]
fn trouble_of_an_earlier_turn_of_the_session_is_no_cause() {
    let of = |line, turn| with_field(with_field(line, "session", "s1"), "turn", turn);
    let failures = failures(vec![
        of(line(at(1), "mailer", Level::Warn, "slow"), "8"),
        with_field(line(at(2), "backupd", Level::Info, "opened"), "session", "s1"),
        of(line(at(3), "mailer", Level::Error, "no answer"), "9"),
    ]);
    let failure = failure(&failures, "no answer");
    assert_eq!(messages(&failure.related), ["opened"]);
    assert_eq!(failure.cause, Cause::NotLogged);
}

#[test]
fn a_hidden_field_joins_nothing_and_leaks_nothing() {
    let hide = |mut line: Line, name: &str| {
        line.fields.push(Field {
            name: name.to_owned(),
            value: Shown::Hidden("<text, 6 bytes>".to_owned()),
        });
        line
    };
    let failures = failures(vec![
        hide(line(at(1), "backupd", Level::Warn, "the login ended"), "turn"),
        hide(hide(line(at(2), "mailer", Level::Error, "no answer"), "turn"), "cause"),
    ]);
    let failure = failure(&failures, "no answer");
    assert_eq!(failure.related, [], "two hidden values may differ");
    assert_eq!(failure.cause, Cause::Named("<text, 6 bytes>".to_owned()));
}

#[test]
fn two_failures_at_one_time_are_not_cause_and_effect() {
    let lines = vec![
        line(at(10), "backupd", Level::Error, "no room"),
        line(at(10), "mailer", Level::Error, "no answer"),
        line(at(9), "mailer", Level::Warn, "slow"),
    ];
    let answer = answer(&[&FakeSource::new(lines)], &question(Wanted::Why));
    assert_eq!(answer.failures.len(), 2);
    for failure in &answer.failures {
        assert_eq!(failure.cause, Cause::NotLogged, "{}", failure.line.message);
        assert!(
            failure
                .related
                .iter()
                .all(|l| l.by == Link::Time && l.line.place == failure.line.place),
            "context of its own program"
        );
    }
    let failed = failure(&answer.failures, "no answer");
    assert_eq!(messages(&failed.related), ["slow"]);
    let shown = answer.failures.first().unwrap();
    let beside = answer.beside.first().unwrap();
    assert_eq!(answer.beside.len(), 1);
    assert_ne!(beside.kind, shown.kind, "the other one stands beside");
}

#[test]
fn a_decision_in_the_trace_shows_among_the_lines() {
    let decided = |seconds, reason| {
        let mut record = line(at(seconds), "mailer", Level::Info, "decided");
        record.target = DECIDED_TARGET.to_owned();
        in_trace(with_field(record, "reason", reason), 1)
    };
    let failures = failures(vec![
        decided(1, "renewal is off"),
        decided(2, "no other login"),
        in_trace(line(at(3), "mailer", Level::Error, "no answer"), 1),
    ]);
    let failure = failure(&failures, "no answer");
    let reasons: Vec<_> = failure.related.iter().filter_map(|l| l.line.field("reason")).collect();
    assert_eq!(
        reasons,
        ["renewal is off", "no other login"],
        "neither folds into the other"
    );
    assert_eq!(failure.cause, Cause::NotLogged, "a decision is shown, not blamed");
}

#[test]
fn a_kind_is_shown_once_by_the_error_nearest_to_the_moment() {
    let lines = || {
        vec![
            line(at(10), "mailer", Level::Error, "no answer"),
            line(at(20), "mailer", Level::Error, "no answer"),
            line(at(30), "mailer", Level::Error, "no answer"),
            line(at(25), "backupd", Level::Error, "no room"),
        ]
    };
    let shown =
        |answer: Answer| -> Vec<(i64, u64)> { answer.failures.iter().map(|f| (f.line.at.0, f.count.get())).collect() };
    let source = FakeSource::new(lines());
    let mut asked = question(Wanted::Errors);
    assert_eq!(
        shown(answer(&[&source], &asked)),
        [(at(30), 3), (at(25), 1)],
        "the newest first"
    );
    asked.at = Some(Utc(at(12)));
    assert_eq!(
        shown(answer(&[&source], &asked)),
        [(at(10), 3), (at(25), 1)],
        "the nearest first"
    );
    asked.at = Some(Utc(at(15)));
    assert_eq!(
        shown(answer(&[&source], &asked)).first(),
        Some(&(at(20), 3)),
        "of two as near the newer"
    );
}

#[test]
fn failures_past_the_limit_are_counted() {
    let lines = (0..5).map(|n| line(at(n), "mailer", Level::Error, &format!("failure {n}")));
    let mut asked = question(Wanted::Errors);
    asked.limits.given_max = Count::new(2);
    let answer = answer(&[&FakeSource::new(lines.collect())], &asked);
    assert_eq!(answer.failures.len(), 2);
    let cut = Gap::Cut {
        what: "failures".to_owned(),
        given: Count::new(2),
        of: Some(Count::new(5)),
    };
    assert_eq!(answer.gaps, [cut]);
}

#[test]
fn a_trace_past_the_limit_keeps_its_trouble() {
    let mut lines: Vec<Line> = (10..400)
        .map(|n| in_trace(line(at(n), "mailer", Level::Info, &format!("step {n}")), 1))
        .collect();
    lines.push(in_trace(line(at(1), "backupd", Level::Warn, "the login ended"), 1));
    lines.push(in_trace(line(at(500), "mailer", Level::Error, "no answer"), 1));
    let answer = answer(&[&FakeSource::new(lines)], &question(Wanted::Errors));
    let failure = failure(&answer.failures, "no answer");
    assert_eq!(failure.related.len(), RELATED_MAX);
    assert_eq!(messages(&failure.related).first(), Some(&"the login ended"));
    assert!(
        answer
            .gaps
            .iter()
            .any(|g| matches!(g, Gap::Cut { what, .. } if what == "related lines")),
        "{:?}",
        answer.gaps
    );
}

#[test]
fn a_unit_and_a_run_that_died_without_an_error_are_failures() {
    let mut source = FakeSource::new(vec![
        line(at(9), "backupd", Level::Info, "copying"),
        systemd(10, "mailer", &[("unit_result", "oom-kill")]),
        systemd(11, "mailer", &[("job_type", "start"), ("job_result", "done")]),
    ]);
    let run = |end, last| RunInfo {
        place: line(0, "backupd", Level::Info, "").place,
        version: "1".to_owned(),
        started: Utc(at(0)),
        end,
        last: Some(Utc(at(last))),
        last_lines: Vec::new(),
        threads: Vec::new(),
        lanes: None,
    };
    source.runs = vec![
        run(RunEnd::Killed, 9),
        run(RunEnd::Finished, 8),
        run(RunEnd::Running, 7),
        run(RunEnd::Killed, 4000),
    ];
    let mut asked = question(Wanted::Errors);
    let failures = answer(&[&source], &asked).failures;
    let units: Vec<&str> = failures.iter().map(|f| f.kind.unit.as_str()).collect();
    assert_eq!(units, ["mailer", "backupd"], "one killed run in the window");
    let unit = failures.first().unwrap();
    assert_eq!(unit.cause, Cause::Named("oom-kill".to_owned()));
    let killed = failures.last().unwrap();
    assert_eq!((killed.count.get(), killed.line.at), (1, Utc(at(9))));
    assert_eq!(killed.cause, Cause::NotLogged);
    assert_eq!(messages(&killed.related), ["copying"], "what it did last");

    asked.about.text = Some("copying".to_owned());
    assert_eq!(answer(&[&source], &asked).failures, [], "a killed run holds no text");
}

#[test]
fn a_window_without_errors_has_no_failure() {
    let source = FakeSource::new(vec![line(at(1), "mailer", Level::Warn, "slow")]);
    for source in [&source, &FakeSource::default()] {
        let answer = answer(&[source], &question(Wanted::Why));
        assert_eq!((answer.failures, answer.beside), (Vec::new(), Vec::new()));
        assert_eq!(answer.gaps, []);
    }
}

#[test]
fn what_a_source_could_not_read_is_said() {
    let mut source = FakeSource::new(failed_request());
    let gap = Gap::Unreadable {
        what: "a piece".to_owned(),
        why: "it is damaged".to_owned(),
    };
    source.gaps = vec![gap.clone()];
    let answer = answer(&[&source], &question(Wanted::Errors));
    assert_eq!(answer.gaps, [gap], "once, however many scans met it");
    assert_eq!(answer.failures.len(), 2, "the rest is still answered");
}

#[test]
fn changes_come_newest_first_and_before_the_failure() {
    let mut decided = changed(4, "renewal");
    decided.target = DECIDED_TARGET.to_owned();
    let source = FakeSource::new(vec![
        changed(-8 * DAY, "older"),
        changed(-DAY, "cutover"),
        changed(3, "settings"),
        systemd(5, "backupd", &[("job_type", "restart"), ("job_result", "done")]),
        decided,
        line(at(6), "mailer", Level::Error, "no answer"),
    ]);
    let subjects = |wanted| -> Vec<String> {
        let mut asked = question(wanted);
        asked.about.units = vec!["mailer".to_owned()];
        answer(&[&source], &asked)
            .changes
            .into_iter()
            .map(|c| c.subject)
            .collect()
    };
    assert_eq!(
        subjects(Wanted::Changes),
        ["backupd", "settings"],
        "of the window, of every program"
    );
    assert_eq!(
        subjects(Wanted::Why),
        ["backupd", "settings", "cutover"],
        "and of 7 days before"
    );
}

#[test]
fn a_unit_started_often_hides_no_other_change() {
    let mut lines: Vec<Line> = (10..310)
        .map(|s| systemd(s, "backupd", &[("job_type", "start"), ("job_result", "done")]))
        .collect();
    lines.push(changed(1, "settings"));
    let answer = answer(&[&FakeSource::new(lines)], &question(Wanted::Changes));
    let subjects: Vec<&str> = answer.changes.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["backupd", "settings"]);
    let newest = &answer.changes.first().unwrap().line;
    let repeats = newest.repeats.unwrap();
    assert_eq!(newest.at, Utc(at(309)));
    assert_eq!((repeats.count.get(), repeats.last), (300, Utc(at(10))));
    assert_eq!(answer.gaps, [], "nothing was cut");
}

#[test]
fn changes_past_the_limit_are_named() {
    let lines = (0..5).map(|n| changed(n, &format!("setting {n}"))).collect();
    let mut asked = question(Wanted::Changes);
    asked.limits.given_max = Count::new(2);
    let answer = answer(&[&FakeSource::new(lines)], &asked);
    let subjects: Vec<&str> = answer.changes.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["setting 4", "setting 3"]);
    let cut = Gap::Cut {
        what: "changes".to_owned(),
        given: Count::new(2),
        of: None,
    };
    assert_eq!(answer.gaps, [cut]);
}

#[test]
fn beside_a_failure_stand_other_programs_near_it() {
    let source = FakeSource::new(vec![
        in_trace(line(at(1000), "mailer", Level::Error, "no answer"), 1),
        in_trace(line(at(999), "relay", Level::Error, "passed on"), 1),
        line(at(1001), "mailer", Level::Error, "its own other failure"),
        line(at(1120), "backupd", Level::Error, "no room"),
        line(at(1010), "backupd", Level::Error, "no room"),
        line(at(880), "clock", Level::Error, "no time"),
        line(at(879), "early", Level::Error, "too early"),
        line(at(1121), "late", Level::Error, "too late"),
        line(at(1005), "calm", Level::Warn, "slow"),
        systemd(1020, "printer", &[("unit_result", "signal")]),
    ]);
    let mut asked = question(Wanted::Why);
    asked.at = Some(Utc(at(1000)));
    asked.about.units = vec!["mailer".to_owned()];
    let beside: Vec<_> = answer(&[&source], &asked)
        .beside
        .into_iter()
        .map(|b| (b.place.unit, b.first.0, b.count.get()))
        .collect();
    let expected = [("clock", 880, 1), ("backupd", 1010, 2), ("printer", 1020, 1)];
    assert_eq!(
        beside,
        expected.map(|(unit, seconds, count)| (unit.to_owned(), at(seconds), count)),
        "each kind once, by time; one of its trace stands among its lines"
    );
}

#[test]
fn the_errors_of_a_window_are_read_once() {
    let source = |second: i64| {
        let lines = vec![
            line(at(second), "mailer", Level::Error, "no answer"),
            line(at(second + 60), "backupd", Level::Error, "no room"),
            line(at(second - 60), "clock", Level::Error, "no time"),
        ];
        Noting::new(lines, None)
    };
    let mut asked = question(Wanted::Why);
    // The time around the second failure begins before the window
    for (second, scans) in [(1000, 2), (30, 3)] {
        let source = source(second);
        asked.at = Some(Utc(at(second)));
        let answer = answer_of(&[&source], &asked);
        let beside: Vec<&str> = answer.beside.iter().map(|b| b.place.unit.as_str()).collect();
        assert_eq!(beside, ["clock", "backupd"], "both sides of the failure at {second}");
        let read = source.scans.borrow();
        let errors = read.iter().filter(|about| about.level == Some(Level::Error)).count();
        assert_eq!(
            errors, scans,
            "the window, all files for the history, and what is outside the window"
        );
    }
}

/// A source that notes what each scan looks for, and says of each one that begins before its log that it does.
struct Noting {
    source: FakeSource,
    begins: Option<Utc>,
    /// The gaps of its runs.
    of_runs: Vec<Gap>,
    /// Whether it says that its lines may be linked.
    has_links: bool,
    scans: RefCell<Vec<About>>,
}

impl Noting {
    fn new(lines: Vec<Line>, begins: Option<Utc>) -> Self {
        Self {
            source: FakeSource::new(lines),
            begins,
            of_runs: Vec::new(),
            has_links: true,
            scans: RefCell::default(),
        }
    }
}

impl Source for Noting {
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap> {
        self.scans.borrow_mut().push(scan.about.clone());
        let mut gaps = self.source.scan(scan, each);
        if let Some(at) = self.begins.filter(|at| scan.window.from < *at) {
            let place = line(0, "", Level::Info, "").place;
            gaps.push(Gap::BeginsLater { place, at });
        }
        gaps
    }

    fn runs(&self, _window: Window, _about: &About, _sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
        (Vec::new(), self.of_runs.clone())
    }

    fn has_links(&self) -> bool {
        self.has_links
    }

    fn begins(&self) -> Vec<Begin> {
        Vec::new()
    }
}

/// `line` with each of `fields`.
fn with(line: Line, fields: &[(&str, &str)]) -> Line {
    fields.iter().fold(line, |line, (k, v)| with_field(line, k, v))
}

/// That the warning `slow` is neither the cause of the failure `no answer` nor linked to it by more than time.
fn assert_apart(lines: Vec<Line>, case: &str) {
    let failures = failures(lines);
    let failure = failure(&failures, "no answer");
    assert_eq!(failure.cause, Cause::NotLogged, "{case}");
    let linked = |l: &Linked| l.line.message == "slow" && l.by != Link::Time;
    assert!(!failure.related.iter().any(linked), "{case}: {:?}", failure.related);
}

#[test]
fn trouble_of_another_session_or_turn_is_never_the_cause() {
    let slow = |fields: &[(&str, &str)]| with(line(at(3), "backupd", Level::Warn, "slow"), fields);
    let failed = |fields: &[(&str, &str)]| with(line(at(9), "mailer", Level::Error, "no answer"), fields);
    let runs = |fields: &[(&str, &str)]| with(line(at(2), "backupd", Level::Info, "runs"), fields);
    let long = Nanos::new(4_000_000_000);

    assert_apart(
        vec![
            slow(&[("session", "s2"), ("turn", "3")]),
            failed(&[("session", "s1"), ("turn", "3")]),
        ],
        "turns that count anew in each session",
    );
    assert_apart(
        vec![
            in_trace(runs(&[("turn", "9")]), 2),
            in_trace(slow(&[("turn", "8")]), 2),
            failed(&[("turn", "9")]),
        ],
        "another turn in a trace that the turn joins",
    );
    assert_apart(
        vec![slow(&[("session", "s1"), ("turn", "8")]), failed(&[("session", "s1")])],
        "a turn of the session, when the failure names none",
    );
    let mut in_turn = in_trace(slow(&[]), 2);
    in_turn.parent = as_span(in_turn.clone(), 1, long, None).span;
    assert_apart(
        vec![
            in_trace(runs(&[("session", "s1")]), 2),
            in_trace(as_span(runs(&[("turn", "8")]), 1, long, None), 2),
            in_turn.clone(),
            failed(&[("session", "s1"), ("turn", "9")]),
        ],
        "a trace as long as the session",
    );
    assert_apart(
        vec![
            in_trace(runs(&[("turn", "9")]), 2),
            in_trace(as_span(runs(&[("turn", "8")]), 1, long, None), 2),
            in_turn,
            failed(&[("turn", "9")]),
        ],
        "a line in the span of another turn, in a trace that the turn joins",
    );
    let mut hidden = slow(&[("session", "s1")]);
    hidden.fields.push(Field {
        name: "turn".to_owned(),
        value: Shown::Hidden("<text, 1 byte>".to_owned()),
    });
    assert_apart(
        vec![hidden, failed(&[("session", "s1"), ("turn", "9")])],
        "a hidden turn may be another",
    );
}

#[test]
fn failures_past_those_looked_into_are_left_out_and_told() {
    let mut lines = Vec::new();
    for n in 1..=40_u8 {
        let second = i64::from(n) * 10;
        lines.push(in_trace(line(at(second), "backupd", Level::Warn, "slow"), n));
        let failed = line(at(second + 1), "mailer", Level::Error, &format!("failure {n}"));
        lines.push(in_trace(failed, n));
    }
    let answer = answer(&[&FakeSource::new(lines)], &question(Wanted::Errors));
    for failure in &answer.failures {
        assert_eq!(
            earlier(failure),
            Some(("slow", &Link::Trace)),
            "{}",
            failure.line.message
        );
    }
    let given = u64::try_from(answer.failures.len()).unwrap();
    assert!(given < 40);
    let cut = Gap::Cut {
        what: "failures".to_owned(),
        given: Count::new(given),
        of: Some(Count::new(40)),
    };
    assert_eq!(answer.gaps, [cut]);
}

#[test]
fn failures_near_each_other_share_their_scans() {
    let mut lines = Vec::new();
    for n in 0..20_i64 {
        let trace = if n % 2 == 0 { 1 } else { 2 };
        let failed = line(at(n * 10), "mailer", Level::Error, &format!("failure {n}"));
        lines.push(in_trace(with_field(failed, "turn", "9"), trace));
    }
    let source = Noting::new(lines, None);
    let answer = answer_of(&[&source], &question(Wanted::Errors));
    assert_eq!(answer.failures.len(), 20);
    for failure in &answer.failures {
        assert_eq!(
            failure.related.len(),
            19,
            "each has all others: {}",
            failure.line.message
        );
    }
    assert_eq!(links_scanned(&source), 1, "the traces and the turn at once");
}

/// How many scans of `source` looked for lines that belong to failures: the others ask for failures.
fn links_scanned(source: &Noting) -> usize {
    let scans = source.scans.borrow();
    let for_links = |about: &&About| about.level.is_none() && about.targets.is_empty();
    scans.iter().filter(for_links).count()
}

#[test]
fn the_traces_a_field_leads_to_share_a_scan() {
    // The turn stands on the spans alone, so the first scan has to find it, and the turn leads to other traces
    let span = |trace: u8, second: i64, unit: &str| {
        let line = with_field(line(at(second), unit, Level::Info, "turn"), "turn", "9");
        in_trace(as_span(line, trace, Nanos::new(9_000_000_000), None), trace)
    };
    let within = |mut line: Line, trace: u8| {
        line.parent = as_span(line.clone(), trace, Nanos::new(0), None).span;
        in_trace(line, trace)
    };
    let lines = vec![
        span(1, 1, "mailer"),
        span(2, 2, "backupd"),
        span(3, 2, "relay"),
        within(line(at(3), "backupd", Level::Warn, "the login ended"), 2),
        within(line(at(4), "relay", Level::Warn, "slow"), 3),
        within(line(at(5), "mailer", Level::Error, "no answer"), 1),
    ];
    let source = Noting::new(lines, None);
    let answer = answer_of(&[&source], &question(Wanted::Errors));
    let failure = failure(&answer.failures, "no answer");
    let by = Link::Field("turn".to_owned());
    assert_eq!(earlier(failure), Some(("the login ended", &by)));
    assert_eq!(failure.related.len(), 5, "{:?}", messages(&failure.related));
    assert_eq!(links_scanned(&source), 3, "the trace, its turn, the two other traces");
}

#[test]
fn a_source_without_links_is_read_for_nearby_lines_only() {
    let mut journal = Noting::new(vec![line(at(2), "mailer", Level::Info, "started")], None);
    journal.has_links = false;
    let failed = line(at(3), "mailer", Level::Error, "no answer");
    let runs = FakeSource::new(vec![
        in_trace(line(at(1), "mailer", Level::Info, "asks"), 1),
        in_trace(failed.clone(), 1),
    ]);
    let linked = answer_of(&[&runs, &journal], &question(Wanted::Errors));
    assert_eq!(messages(&failure(&linked.failures, "no answer").related), ["asks"]);
    assert_eq!(links_scanned(&journal), 0, "the trace is not looked for in it");
    let alone = answer_of(&[&FakeSource::new(vec![failed]), &journal], &question(Wanted::Errors));
    assert_eq!(messages(&failure(&alone.failures, "no answer").related), ["started"]);
    assert_eq!(links_scanned(&journal), 1, "its program's lines are");
}

#[test]
fn failures_that_nothing_links_share_the_scan_around_them() {
    let lines = vec![
        line(at(1), "mailer", Level::Info, "sending"),
        line(at(2), "backupd", Level::Info, "copying"),
        line(at(3), "mailer", Level::Error, "no answer"),
        line(at(4), "backupd", Level::Error, "no room"),
    ];
    let source = Noting::new(lines, None);
    let answer = answer_of(&[&source], &question(Wanted::Errors));
    let related = |message: &str| messages(&failure(&answer.failures, message).related);
    assert_eq!(related("no answer"), ["sending"], "its own program's");
    assert_eq!(related("no room"), ["copying"], "its own program's");
    assert_eq!(links_scanned(&source), 1);
}

#[test]
fn a_warning_after_a_thousand_decisions_is_still_the_cause() {
    let mut lines: Vec<Line> = (0..3000)
        .map(|n| {
            let mut decided = line(WINDOW.from.0 + n, "mailer", Level::Info, "decided");
            decided.target = DECIDED_TARGET.to_owned();
            in_trace(decided, 1)
        })
        .collect();
    lines.push(in_trace(line(at(1), "backupd", Level::Warn, "slow"), 1));
    lines.push(in_trace(line(at(2), "mailer", Level::Error, "no answer"), 1));
    let failures = failures(lines);
    let failure = failure(&failures, "no answer");
    assert_eq!(earlier(failure), Some(("slow", &Link::Trace)));
}

#[test]
fn a_log_that_begins_before_the_window_lacks_nothing() {
    let lines = || {
        vec![
            line(at(60), "mailer", Level::Error, "no answer"),
            line(at(61), "backupd", Level::Error, "no room"),
        ]
    };
    for wanted in [Wanted::Errors, Wanted::Changes, Wanted::Why] {
        let source = Noting::new(lines(), Some(Utc(at(-30))));
        let answer = answer_of(&[&source], &question(wanted));
        assert_eq!(answer.gaps, [], "{wanted:?}: it begins half a minute before");
    }
    let source = Noting::new(lines(), Some(Utc(at(30))));
    let answer = answer_of(&[&source], &question(Wanted::Changes));
    assert_eq!(answer.gaps.len(), 1, "it begins in the window");
}

#[test]
fn lines_of_a_linked_kind_in_other_traces_stand_beside() {
    let passed = |seconds, trace| in_trace(line(at(seconds), "relay", Level::Error, "passed on"), trace);
    let mut lines = vec![
        in_trace(line(at(100), "mailer", Level::Error, "no answer"), 1),
        passed(99, 1),
    ];
    lines.extend((101..151).map(|second| passed(second, 2)));
    let mut asked = question(Wanted::Why);
    asked.at = Some(Utc(at(100)));
    let answer = answer(&[&FakeSource::new(lines)], &asked);
    let beside: Vec<(&str, u64)> = answer
        .beside
        .iter()
        .map(|b| (b.place.unit.as_str(), b.count.get()))
        .collect();
    assert_eq!(beside, [("relay", 50)], "without the one of the failure's trace");
}

#[test]
fn what_a_field_links_does_not_stand_beside() {
    let refused = |seconds, turn| with_field(line(at(seconds), "relay", Level::Error, "refused"), "turn", turn);
    let source = FakeSource::new(vec![
        with_field(line(at(100), "mailer", Level::Error, "no answer"), "turn", "9"),
        refused(99, "9"),
        refused(101, "8"),
    ]);
    let mut asked = question(Wanted::Why);
    asked.at = Some(Utc(at(100)));
    let answer = answer(&[&source], &asked);
    let beside: Vec<(Utc, u64)> = answer.beside.iter().map(|b| (b.first, b.count.get())).collect();
    assert_eq!(beside, [(Utc(at(101)), 1)], "the one of another turn");
}

#[test]
fn a_program_that_dies_at_each_start_stands_beside_once() {
    let mut lines = vec![line(at(120), "mailer", Level::Error, "no answer")];
    lines.extend((0..240).map(|second| {
        let mut died = line(at(second), "backupd", Level::Error, "no room");
        died.place.run = format!("{second}");
        died
    }));
    let mut asked = question(Wanted::Why);
    asked.at = Some(Utc(at(120)));
    asked.about.units = vec!["mailer".to_owned()];
    let answer = answer(&[&FakeSource::new(lines)], &asked);
    let beside = answer.beside.first().unwrap();
    assert_eq!((answer.beside.len(), beside.count.get()), (1, 240));
    assert_eq!(
        (beside.first, beside.place.run.as_str()),
        (Utc(at(0)), "0"),
        "by its first"
    );
}

#[test]
fn a_line_of_the_trace_that_names_another_turn_is_shown_and_no_cause() {
    let slow =
        |second, fields: &[(&str, &str)]| in_trace(with(line(at(second), "backupd", Level::Warn, "slow"), fields), 1);
    let failed = in_trace(
        with_field(line(at(9), "mailer", Level::Error, "no answer"), "turn", "9"),
        1,
    );
    let turn = |span, turn| {
        let turn = with_field(line(at(1), "mailer", Level::Info, "turn"), "turn", turn);
        in_trace(as_span(turn, span, Nanos::new(7_000_000_000), None), 1)
    };
    let within = |mut line: Line, span| {
        line.parent = as_span(line.clone(), span, Nanos::new(0), None).span;
        line
    };
    let cause = |lines: Vec<Line>| {
        let failures = failures(lines);
        let failure = failure(&failures, "no answer");
        assert!(
            messages(&failure.related).contains(&"slow"),
            "it is of the trace, so it is shown"
        );
        earlier(failure).is_some()
    };
    assert!(!cause(vec![slow(3, &[("turn", "8")]), failed.clone()]), "another turn");
    assert!(
        !cause(vec![turn(1, "8"), within(slow(3, &[]), 1), failed.clone()]),
        "in the span of another turn"
    );
    assert!(cause(vec![slow(3, &[]), failed.clone()]), "it names none");
    assert!(cause(vec![slow(3, &[("turn", "9")]), failed.clone()]), "the same turn");
    assert!(
        cause(vec![
            turn(1, "9"),
            within(slow(3, &[("turn", "b-1")]), 1),
            failed.clone()
        ]),
        "a turn that the failure's turn made"
    );
    let inner = || {
        let failed = line(at(9), "mailer", Level::Error, "no answer");
        within(in_trace(with_field(failed, "turn", "b-1"), 1), 1)
    };
    assert!(
        cause(vec![turn(1, "9"), slow(3, &[("turn", "9")]), inner()]),
        "the turn that made the failure's turn"
    );
    assert!(
        !cause(vec![turn(1, "9"), within(slow(3, &[("turn", "b-2")]), 1), inner()]),
        "another turn that the same turn made"
    );

    let failures = failures(vec![slow(3, &[("turn", "8")]), slow(4, &[]), failed]);
    let failure = failure(&failures, "no answer");
    let blamed = match &failure.cause {
        Cause::Earlier(cause) => Some(cause.line.at),
        _ => None,
    };
    assert_eq!(blamed, Some(Utc(at(4))), "the two do not fold into one");
}

#[test]
fn what_a_run_lost_in_its_whole_time_is_no_gap_of_the_window() {
    let mut source = Noting::new(vec![line(at(9), "mailer", Level::Error, "refused")], None);
    let unread = Gap::Unreadable {
        what: "log".to_owned(),
        why: "torn".to_owned(),
    };
    source.of_runs = vec![
        Gap::Lost {
            place: line(0, "mailer", Level::Info, "").place,
            by: LostBy::Buffer,
            count: Count::new(5),
        },
        Gap::Cut {
            what: "threads".to_owned(),
            given: Count::new(100),
            of: None,
        },
        unread.clone(),
    ];
    assert_eq!(answer_of(&[&source], &question(Wanted::Errors)).gaps, [unread]);
}
