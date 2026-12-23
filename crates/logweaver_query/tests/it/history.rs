//! Since when failures occur and how they are spread; what went silent.

use exact_units::{Count, Nanos};
use logweaver_answer::{
    About, Answer, Gap, Limits, Line, LostBy, Pace, Question, Quiet, RunEnd, RunInfo, Sight, Since, SourceKind, Utc,
    Wanted, Window,
};
use logweaver_core::Level;
use logweaver_query::ask::{Desk, ask};
use logweaver_query::fakes::{FakeSource, line, with_field};
use logweaver_query::source::Begin;

const SECOND: i64 = 1_000_000_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The time now.
const NOW: i64 = 10 * DAY;

fn asked(source: &FakeSource, from: i64, wanted: Wanted, limits: Limits) -> Answer {
    let question = Question {
        window: Window {
            from: Utc(from),
            to: Utc(NOW + HOUR),
        },
        at: None,
        about: About::default(),
        wanted,
        limits,
    };
    let desk = Desk {
        host: "north",
        sources: &[source],
        sight: Sight::Plain,
        now: Utc(NOW),
    };
    ask(desk, &question)
}

/// The history of what failed in the last hour.
fn history(source: &FakeSource) -> Answer {
    asked(source, NOW - HOUR, Wanted::History, Limits::default())
}

/// What went silent in the last five days.
fn quiet(source: &FakeSource) -> Vec<Quiet> {
    asked(source, NOW - 5 * DAY, Wanted::Quiet, Limits::default()).quiet
}

/// Lines of `unit` every `every` up to `last`, `count` of them.
fn every(unit: &str, level: Level, message: &str, every: i64, last: i64, count: i64) -> Vec<Line> {
    (0..count)
        .map(|n| line(last.saturating_sub(n.saturating_mul(every)), unit, level, message))
        .collect()
}

/// A source whose log of each unit begins at `begin`.
fn since(begin: i64, lines: Vec<Line>) -> FakeSource {
    let mut begins: Vec<Begin> = Vec::new();
    for line in &lines {
        if begins.iter().all(|b| b.place != line.place) {
            begins.push(Begin {
                place: line.place.clone(),
                at: Utc(begin),
            });
        }
    }
    FakeSource {
        begins,
        ..FakeSource::new(lines)
    }
}

fn run(unit: &str, id: &str, started: i64, last: i64, end: RunEnd) -> RunInfo {
    let mut place = line(started, unit, Level::Info, "").place;
    id.clone_into(&mut place.run);
    RunInfo {
        place,
        version: "1.0.0".to_owned(),
        started: Utc(started),
        end,
        last: Some(Utc(last)),
        last_lines: Vec::new(),
        threads: Vec::new(),
        lanes: None,
    }
}

#[test]
fn a_kind_that_began_before_the_files_do_began_at_least_then() {
    let checks = every("mailer", Level::Error, "check failed", 15 * MINUTE, NOW, 400);
    let first = NOW - 399 * 15 * MINUTE;
    for begin in [first, first - 20 * MINUTE] {
        let answer = history(&since(begin, checks.clone()));
        let found = answer.history.first().unwrap();
        assert_eq!(found.since, Since::AtLeast(Utc(first)), "the log begins at {begin}");
        assert_eq!(found.pace, Pace::Steady(Nanos::new((15 * MINUTE).unsigned_abs())));
    }
}

#[test]
fn a_kind_the_older_files_do_not_hold_began_at_its_first_error() {
    let checks = every("mailer", Level::Error, "check failed", 15 * MINUTE, NOW, 400);
    let answer = history(&since(0, checks));
    let found = answer.history.first().unwrap();
    assert_eq!(found.since, Since::Exactly(Utc(NOW - 399 * 15 * MINUTE)));
    assert_eq!((found.count.get(), found.last), (400, Utc(NOW)));
    assert_eq!(answer.gaps, []);
}

#[test]
fn a_log_whose_beginning_is_unknown_proves_no_beginning() {
    let source = FakeSource::new(vec![line(NOW, "mailer", Level::Error, "down")]);
    let answer = history(&source);
    let found = answer.history.first().unwrap();
    assert_eq!(found.since, Since::AtLeast(Utc(NOW)));
    assert_eq!(found.pace, Pace::Few);
}

#[test]
fn a_history_with_a_gap_proves_no_beginning() {
    let mut source = since(0, vec![line(NOW, "mailer", Level::Error, "down")]);
    source.gaps = vec![Gap::Unreadable {
        what: "piece 3".to_owned(),
        why: "damaged".to_owned(),
    }];
    let answer = history(&source);
    assert_eq!(answer.history.first().unwrap().since, Since::AtLeast(Utc(NOW)));
    assert_eq!(answer.gaps, source.gaps, "said once");
}

#[test]
fn bursts_are_told_by_time() {
    let mut lines = every("store", Level::Error, "disk slow", SECOND, NOW, 5);
    lines.extend(every("store", Level::Error, "disk slow", SECOND, NOW - 2 * DAY, 8));
    let answer = history(&since(0, lines));
    let bursts: Vec<(u64, Utc)> = match &answer.history.first().unwrap().pace {
        Pace::Bursts(bursts) => bursts.iter().map(|burst| (burst.count.get(), burst.last)).collect(),
        _ => Vec::new(),
    };
    assert_eq!(bursts, [(8, Utc(NOW - 2 * DAY)), (5, Utc(NOW))]);
}

#[test]
fn only_what_failed_in_the_window_has_a_history_the_oldest_first() {
    let mut lines = vec![
        line(NOW - DAY, "store", Level::Error, "over long ago"),
        line(NOW, "store", Level::Info, "fine"),
        line(NOW, "store", Level::Warn, "slow"),
        line(NOW, "bot", Level::Error, "new"),
    ];
    lines.extend(every("mailer", Level::Error, "old", DAY, NOW, 3));
    let answer = history(&since(0, lines));
    let kinds: Vec<&str> = answer.history.iter().map(|h| h.kind.text.as_str()).collect();
    assert_eq!(kinds, ["old", "new"]);
    assert_eq!(answer.history.first().unwrap().count.get(), 3);
}

#[test]
fn a_unit_systemd_calls_failed_has_a_history() {
    let failed = |at| {
        let mut entry = line(at, "backupd", Level::Warn, "Failed with result 'exit-code'.");
        entry.place.source = SourceKind::Journal;
        entry.target = "systemd".to_owned();
        with_field(entry, "unit_result", "exit-code")
    };
    let mut source = FakeSource::new(vec![failed(NOW), failed(NOW - DAY)]);
    let mut place = failed(NOW).place;
    place.unit.clear();
    // The journal begins for all units at once
    source.begins = vec![Begin { place, at: Utc(0) }];
    let answer = history(&source);
    let found = answer.history.first().unwrap();
    assert_eq!(found.count.get(), 2);
    assert_eq!(found.since, Since::Exactly(Utc(NOW - DAY)));
}

#[test]
fn a_unit_that_failed_is_found_below_a_warning() {
    let mut entry = line(NOW, "backupd", Level::Info, "Dependency failed for Nightly copies.");
    entry.place.source = SourceKind::Journal;
    entry.target = "systemd".to_owned();
    let answer = history(&FakeSource::new(vec![with_field(entry, "job_result", "dependency")]));
    assert_eq!(answer.history.first().unwrap().count.get(), 1);
}

#[test]
fn killed_runs_have_a_history() {
    let started = |n: i64| NOW - n * DAY;
    let mut source = since(0, vec![line(NOW, "hub", Level::Info, "alive")]);
    source.runs = (0..5)
        .map(|n| run("hub", &n.to_string(), started(n), started(n) + MINUTE, RunEnd::Killed))
        .collect();
    let answer = history(&source);
    let found = answer.history.first().unwrap();
    assert_eq!(found.count.get(), 5);
    assert_eq!(found.since, Since::Exactly(Utc(NOW - 4 * DAY + MINUTE)));
}

#[test]
fn nothing_failed_and_nothing_logged_has_no_history() {
    assert_eq!(history(&FakeSource::default()).history, []);
    let fine = since(0, vec![line(NOW, "store", Level::Info, "fine")]);
    assert_eq!(history(&fine).history, []);
}

#[test]
fn a_heartbeat_that_stopped_is_quiet_the_longest_first() {
    let mut lines = every("hub", Level::Info, "alive", MINUTE, NOW - HOUR, 50);
    lines.extend(every("bot", Level::Debug, "poll", MINUTE, NOW - 2 * HOUR, 50));
    lines.extend(every("store", Level::Info, "synced", MINUTE, NOW, 50));
    let found = quiet(&FakeSource::new(lines));
    let units: Vec<&str> = found.iter().map(|q| q.place.unit.as_str()).collect();
    assert_eq!(units, ["bot", "hub"]);
    let hub = found.last().unwrap();
    assert_eq!((hub.last, hub.count.get()), (Utc(NOW - HOUR), 50));
    assert_eq!(hub.every, Nanos::new(MINUTE.unsigned_abs()));
}

#[test]
fn three_usual_gaps_are_not_yet_silence() {
    let last = |at| quiet(&FakeSource::new(every("hub", Level::Info, "alive", MINUTE, at, 9))).len();
    assert_eq!(last(NOW - 3 * MINUTE), 0);
    assert_eq!(last(NOW - 3 * MINUTE - 1), 1);
}

#[test]
fn silence_needs_five_regular_lines() {
    let count = |n| {
        quiet(&FakeSource::new(every(
            "hub",
            Level::Info,
            "alive",
            MINUTE,
            NOW - DAY,
            n,
        )))
        .len()
    };
    assert_eq!((count(4), count(5)), (0, 1));
    let uneven: Vec<Line> = [0, 1, 5, 25, 125, 625]
        .map(|minutes| line(NOW - 2 * DAY + minutes * MINUTE, "hub", Level::Info, "alive"))
        .into();
    assert_eq!(quiet(&FakeSource::new(uneven)), []);
}

#[test]
fn a_program_that_ended_in_order_is_not_silent() {
    let started = NOW - 3 * HOUR;
    let last = NOW - 2 * HOUR;
    let ending = |end, later: Vec<RunInfo>| {
        let mut source = FakeSource::new(every("hub", Level::Info, "alive", MINUTE, last, 30));
        source.runs = vec![run("hub", "1", started, last, end)];
        source.runs.extend(later);
        quiet(&source).len()
    };
    assert_eq!(ending(RunEnd::Finished, vec![]), 0);
    assert_eq!(ending(RunEnd::Killed, vec![]), 1, "a crash is no order");
    assert_eq!(ending(RunEnd::Running, vec![]), 1);
    let again = |from, end| run("hub", "2", from, from, end);
    assert_eq!(
        ending(RunEnd::Finished, vec![again(NOW - HOUR, RunEnd::Running)]),
        1,
        "the next run lacks it"
    );
    assert_eq!(
        ending(RunEnd::Finished, vec![again(NOW - MINUTE, RunEnd::Running)]),
        0,
        "the next run is too young to say"
    );
    assert_eq!(
        ending(
            RunEnd::Finished,
            vec![run("bot", "2", NOW - HOUR, NOW, RunEnd::Running)]
        ),
        0,
        "another program's run"
    );
}

#[test]
fn a_kind_that_came_once_a_run_is_judged_from_run_to_run() {
    let last = NOW - 6 * HOUR;
    let mut lines = every("prune", Level::Info, "pruned", HOUR, last, 10);
    let mut runs = Vec::new();
    for (n, line) in (0..).zip(&mut lines) {
        line.place.run = format!("{n}");
        runs.push(run("prune", &line.place.run, line.at.0, line.at.0, RunEnd::Finished));
    }
    let mut source = FakeSource::new(lines);
    source.runs = runs;
    let found = quiet(&source);
    assert_eq!(found.len(), 1, "the timer stopped, though each run ended in order");
    assert_eq!(found.first().unwrap().last, Utc(last));
    // The newest run is the first
    source.runs.first_mut().unwrap().end = RunEnd::Running;
    assert_eq!(quiet(&source), [], "its last run goes on");
}

/// What systemd says about `unit` at `at`, with `fields`.
fn told(at: i64, unit: &str, fields: &[(&str, &str)]) -> Line {
    let mut entry = line(at, unit, Level::Info, "systemd says");
    entry.place.source = SourceKind::Journal;
    entry.place.run.clear();
    entry.target = "systemd".to_owned();
    fields
        .iter()
        .fold(entry, |entry, (name, value)| with_field(entry, name, value))
}

/// Lines of `unit` as the journal has them, every `every` up to `last`, `count` of them.
fn journaled(unit: &str, message: &str, apart: i64, last: i64, count: i64) -> Vec<Line> {
    let mut lines = every(unit, Level::Info, message, apart, last, count);
    for line in &mut lines {
        line.place.source = SourceKind::Journal;
        line.place.run.clear();
    }
    lines
}

const BEGINS: [(&str, &str); 1] = [("job_type", "start")];
const STARTED: [(&str, &str); 2] = [("job_type", "start"), ("job_result", "done")];
const STOPPED: [(&str, &str); 2] = [("job_type", "stop"), ("job_result", "done")];
const ENDED: [(&str, &str); 1] = [("unit_result", "success")];
const CRASHED: [(&str, &str); 1] = [("unit_result", "signal")];

#[test]
fn a_service_systemd_stopped_in_order_is_not_silent() {
    let last = NOW - 2 * HOUR;
    let ending = |entries: Vec<Line>| {
        let mut lines = journaled("hub", "alive", MINUTE, last, 30);
        lines.extend(entries);
        quiet(&FakeSource::new(lines)).len()
    };
    let stopped = || told(last + SECOND, "hub", &STOPPED);
    assert_eq!(ending(vec![]), 1, "nothing tells of an end");
    assert_eq!(ending(vec![stopped()]), 0);
    assert_eq!(ending(vec![told(last + SECOND, "hub", &ENDED)]), 0);
    assert_eq!(ending(vec![told(last + SECOND, "hub", &CRASHED), stopped()]), 1);
    assert_eq!(ending(vec![told(last + SECOND, "bot", &STOPPED)]), 1, "another unit");
    let again = |at| vec![stopped(), told(at, "hub", &BEGINS), told(at + 1, "hub", &STARTED)];
    assert_eq!(ending(again(NOW - HOUR)), 1, "it runs again and lacks the line");
    assert_eq!(ending(again(NOW - MINUTE)), 0, "it runs too short to say");
}

#[test]
fn a_timers_unit_in_the_journal_is_judged_from_run_to_run() {
    let last = NOW - 6 * HOUR;
    let mut lines = journaled("prune", "pruned", HOUR, last, 10);
    let runs: Vec<Line> = lines
        .iter()
        .flat_map(|line| {
            let at = |after: i64| line.at.0.saturating_add(after);
            [
                told(at(-SECOND), "prune", &BEGINS),
                told(at(SECOND), "prune", &ENDED),
                // A unit that runs once has started when it ended
                told(at(SECOND + 1), "prune", &STARTED),
            ]
        })
        .collect();
    lines.extend(runs);
    let is_silent = |lines: &[Line]| {
        let found = quiet(&FakeSource::new(lines.to_vec()));
        found.iter().any(|quiet| quiet.kind.text == "pruned")
    };
    assert!(is_silent(&lines), "the timer stopped, though each run ended in order");
    lines.retain(|line| line.at <= Utc(last));
    assert!(!is_silent(&lines), "its last run goes on");
}

#[test]
fn a_history_with_records_lost_proves_no_beginning() {
    let error = line(NOW, "mailer", Level::Error, "down");
    let mut source = since(0, vec![error.clone()]);
    source.gaps = vec![Gap::Lost {
        place: error.place,
        by: LostBy::Buffer,
        count: Count::new(2),
    }];
    let answer = history(&source);
    assert_eq!(answer.history.first().unwrap().since, Since::AtLeast(Utc(NOW)));
}

#[test]
fn an_answer_says_when_hidden_texts_may_be_mixed_in_a_kind() {
    let hidden = |at, text: &str| {
        let mut entry = line(at, "mailer", Level::Error, text);
        entry.place.source = SourceKind::Journal;
        entry
    };
    let says = |lines| {
        let gaps = history(&FakeSource::new(lines)).gaps;
        gaps.iter()
            .any(|gap| matches!(gap, Gap::Unreadable { why, .. } if why.contains("one kind")))
    };
    assert!(says(vec![
        hidden(NOW, "<text, 9 bytes>"),
        hidden(NOW - 1, "<text, 9 bytes>")
    ]));
    assert!(!says(vec![hidden(NOW, "<text, 9 bytes>")]), "one line is no mix");
    assert!(!says(vec![hidden(NOW, "disk full"), hidden(NOW - 1, "disk full")]));
}
