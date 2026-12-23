//! Answers made by hand, read as a person reads them.

use exact_units::{Count, Nanos};
use jiff::Timestamp;
use logweaver_answer::{
    About, Beside, Burst, Cause, Change, Failure, Field, Gap, History, LaneUse, LanesUse, Limits, Line, Link, Linked,
    LostBy, Order, Pace, Quiet, Repeats, RunEnd, RunInfo, Share, Shown, Sight, Since, Slow, Utc, Window,
};
use logweaver_core::Level;
use logweaver_query::fakes::{as_span, line, with_field};

use super::*;

/// `clock` on 12 December 2026.
fn at(clock: &str) -> Utc {
    on("2026-12-12", clock)
}

fn on(day: &str, clock: &str) -> Utc {
    let at: Timestamp = format!("{day}T{clock}Z").parse().unwrap();
    Utc(i64::try_from(at.as_nanosecond()).unwrap())
}

fn question(wanted: Wanted) -> Question {
    Question {
        window: Window {
            from: at("19:23:00"),
            to: at("19:43:00"),
        },
        at: Some(at("19:33:00")),
        about: About::default(),
        wanted,
        limits: Limits::default(),
    }
}

const LINES: Wanted = Wanted::Lines {
    order: Order::Oldest,
    fold: true,
};

fn empty(question: &Question) -> Answer {
    Answer::empty("north", question.window, Sight::Plain)
}

fn written_in(question: &Question, answer: &Answer, width: Option<usize>) -> String {
    let style = Style {
        paint: Paint::OFF,
        zone: TimeZone::UTC,
        width,
    };
    let mut out = Vec::new();
    write(&mut out, question, answer, &style).unwrap();
    String::from_utf8(out).unwrap()
}

fn written(wanted: Wanted, fill: impl FnOnce(&mut Answer)) -> String {
    let question = question(wanted);
    let mut answer = empty(&question);
    fill(&mut answer);
    written_in(&question, &answer, None)
}

fn error(clock: &str, unit: &str, message: &str) -> Line {
    line(at(clock).0, unit, Level::Error, message)
}

fn failure(cause: Cause, related: Vec<Linked>) -> Failure {
    let line = error("19:33:05", "backupd", "upload failed");
    Failure {
        kind: line.kind(),
        line,
        count: Count::new(3),
        cause,
        related,
    }
}

fn linked(line: Line, by: Link) -> Linked {
    Linked { line, by }
}

/// Whether `parts` stand in `text` in this order.
fn in_order(text: &str, parts: &[&str]) {
    let mut rest = text;
    for part in parts {
        let found = rest.split_once(part);
        assert!(
            found.is_some(),
            "{part:?} is missing or too early in:
{text}"
        );
        rest = found.unwrap().1;
    }
}

#[test]
fn why_gives_the_conclusion_the_cause_the_lines_and_the_rest_in_this_order() {
    let text = written(Wanted::Why, |answer| {
        let warning = line(at("19:33:04").0, "store", Level::Warn, "disk nearly full");
        let after = line(at("19:33:06").0, "mailer", Level::Info, "report sent");
        answer.failures = vec![failure(
            Cause::Named("no space left".to_owned()),
            vec![linked(after, Link::Time), linked(warning, Link::Trace)],
        )];
        answer.changes = vec![Change {
            line: line(at("19:30:00").0, "installer", Level::Info, "changed"),
            what: "config".to_owned(),
            subject: "backupd size".to_owned(),
            from: "3".to_owned(),
            to: "5".to_owned(),
            by: "installer".to_owned(),
        }];
        let other = error("19:33:07", "mailer", "queue full");
        answer.beside = vec![Beside {
            kind: other.kind(),
            place: other.place.clone(),
            first: other.at,
            count: Count::new(1),
        }];
        answer.history = vec![History {
            kind: error("19:33:05", "backupd", "upload failed").kind(),
            place: error("19:33:05", "backupd", "upload failed").place,
            since: Since::Exactly(on("2026-12-10", "08:00:00")),
            last: at("19:33:05"),
            count: Count::new(14),
            pace: Pace::Steady(Nanos::new(7_200_000_000_000)),
        }];
        answer.gaps = vec![Gap::HostSilent {
            host: "south".to_owned(),
            why: "no route".to_owned(),
        }];
    });
    assert!(
        text.starts_with("backupd failed at 12 Dec 2026 19:33:05: upload failed (3 errors of this kind)\n"),
        "{text}"
    );
    in_order(
        &text,
        &[
            "Cause: no space left",
            "19:33:04.000 WARN  store: disk nearly full · same trace",
            "19:33:05.000 ERROR backupd: upload failed · this failure",
            "19:33:06.000 INFO  mailer: report sent · at the same time",
            "What changed",
            "19:30:00.000 installer: config backupd size from 3 to 5, by installer",
            "What else failed then:",
            "19:33:07.000 mailer: queue full, 1 error",
            "Since when:",
            "14 errors since 10 Dec 08:00:00.000, the last at 19:33:05.000, about one every 2 h",
            "What this answer lacks:",
            "south did not answer: no route",
        ],
    );
}

#[test]
fn a_cause_that_is_not_logged_reads_plainly() {
    let text = written(Wanted::Why, |answer| {
        answer.failures = vec![failure(Cause::NotLogged, Vec::new())];
    });
    assert!(text.contains("The logs do not say why."), "{text}");
    assert!(!text.contains("Cause"), "{text}");
    in_order(
        &text,
        &["Nothing is logged that changed", "Nothing else failed", "not known"],
    );
}

#[test]
fn an_earlier_line_is_a_cause_unless_time_alone_links_it() {
    let earlier = |by: Link| {
        written(Wanted::Errors, |answer| {
            let warning = line(at("19:33:04").0, "store", Level::Warn, "disk full");
            answer.failures = vec![failure(Cause::Earlier(linked(warning, by)), Vec::new())];
        })
    };
    let text = earlier(Link::Field("job".to_owned()));
    let cause = "Cause: an earlier line, same job: 19:33:04.000 WARN  store: disk full";
    assert!(text.contains(cause), "{text}");
    let text = earlier(Link::Time);
    assert!(text.contains("The logs do not say why."), "{text}");
    assert!(!text.contains("Cause"), "{text}");
}

#[test]
fn a_wanted_list_that_is_empty_says_so() {
    let all = [
        (Wanted::Why, "No failure"),
        (LINES, "No line"),
        (Wanted::Errors, "No error"),
        (Wanted::Runs, "No run"),
        (Wanted::Changes, "No change"),
        (Wanted::History, "No failure"),
        (Wanted::Quiet, "No line that stopped coming"),
        (Wanted::Slow, "No request with a length"),
    ];
    for (wanted, expected) in all {
        let text = written(wanted, |_| {});
        let expected = format!("{expected} from 12 Dec 2026 19:23:00 to 12 Dec 2026 19:43:00.\n");
        assert!(text.starts_with(&expected), "{text}");
    }
    let text = written(Wanted::Errors, |answer| {
        answer.gaps = vec![Gap::NoRight {
            what: "the journal".to_owned(),
            right: "systemd-journal".to_owned(),
        }];
    });
    in_order(
        &text,
        &[
            "No error",
            "could not be read in full",
            "the journal",
            "systemd-journal",
        ],
    );
}

#[test]
fn a_cut_list_names_all_and_cut_reading_does_not() {
    let cut = |what: &str, of: Option<u64>| {
        written(LINES, |answer| {
            answer.gaps = vec![Gap::Cut {
                what: what.to_owned(),
                given: Count::new(200),
                of: of.map(Count::new),
            }];
        })
    };
    let text = cut("lines", Some(1234));
    assert!(
        text.contains("Only 200 of 1234 lines are shown; --all shows more."),
        "{text}"
    );
    assert!(cut("lines", None).contains("there are more; --all"), "not counted");
    let text = cut("records read", None);
    assert!(text.contains("Reading stopped after 200 records;"), "{text}");
    assert!(!text.contains("--all"), "{text}");
}

#[test]
fn a_cut_that_all_does_not_lift_names_no_all() {
    let cut = |what: &str, given: u64, given_max: u32| {
        let mut question = question(Wanted::Why);
        question.limits.given_max = Count::new(given_max);
        let mut answer = empty(&question);
        answer.gaps = vec![Gap::Cut {
            what: what.to_owned(),
            given: Count::new(given),
            of: Some(Count::new(5000)),
        }];
        written_in(&question, &answer, None)
    };
    assert!(cut("failures", 10, 10).contains("Only 10 of 5000 failures are shown; --all shows more."));
    let shorter = "ask about a shorter window or one program.";
    let smaller = cut("failures", 32, 200);
    assert!(smaller.contains(shorter) && !smaller.contains("--all"), "{smaller}");
    let whole = cut("other failures", 1000, u32::MAX);
    assert!(whole.contains(shorter) && !whole.contains("--all"), "{whole}");
    let threads = cut("threads of backupd run 1", 200, 200);
    assert!(
        threads.contains("this limit is fixed.") && !threads.contains("--all"),
        "{threads}"
    );
}

#[test]
fn a_secret_is_not_said_to_be_shown_by_private() {
    let text = written(LINES, |answer| {
        let mut line = error("19:33:05", "backupd", "sign in failed");
        line.fields.push(Field {
            name: "token".to_owned(),
            value: Shown::Hidden("<secret>".to_owned()),
        });
        answer.lines = vec![line];
    });
    assert!(text.contains("token=<secret>\n"), "{text}");
    assert!(!text.contains("--private"), "{text}");
}

#[test]
fn a_hidden_value_reads_as_its_shape_with_one_hint_at_the_end() {
    let hidden = |sight: Sight| {
        written(LINES, |answer| {
            answer.sight = sight;
            let mut line = error("19:33:05", "backupd", "open <text, 6 bytes>");
            line.kind = "open {path}".to_owned();
            for name in ["path", "owner"] {
                line.fields.push(Field {
                    name: name.to_owned(),
                    value: Shown::Hidden("<text, 6 bytes>".to_owned()),
                });
            }
            answer.lines = vec![line.clone(), line];
        })
    };
    let text = hidden(Sight::Plain);
    assert!(text.contains("open <text, 6 bytes> owner=<text, 6 bytes>\n"), "{text}");
    assert_eq!(text.matches("--private").count(), 1, "{text}");
    assert!(text.trim_end().ends_with("--private shows them."), "{text}");
    assert!(!hidden(Sight::Private).contains("--private"), "nothing more to show");
    let text = written(LINES, |answer| answer.lines = vec![error("19:33:05", "backupd", "x")]);
    assert!(!text.contains("--private"), "{text}");
}

#[test]
fn a_field_that_is_the_whole_message_is_not_shown_twice() {
    let text = written(LINES, |answer| {
        let mut line = error("19:33:05", "backupd", "upload failed");
        line.kind = "event src/upload.rs:12".to_owned();
        line.fields = [("message", "upload failed"), ("try", "3")]
            .map(|(name, value)| Field {
                name: name.to_owned(),
                value: Shown::Value(value.to_owned()),
            })
            .to_vec();
        answer.lines = vec![line];
    });
    assert!(text.contains("backupd: upload failed try=3\n"), "{text}");
}

#[test]
fn a_hidden_cause_is_named_once_beside_what_shows_it() {
    let failures = |sight: Sight, cause: &str| {
        written(Wanted::Errors, |answer| {
            answer.sight = sight;
            let failure = failure(Cause::Named(cause.to_owned()), Vec::new());
            answer.failures = vec![failure.clone(), failure];
        })
    };
    for cause in ["<text, 24 bytes>", "open <text, 6 bytes>: denied"] {
        let text = failures(Sight::Plain, cause);
        assert_eq!(text.matches(&format!("Cause: {cause}\n")).count(), 2, "{text}");
        assert_eq!(text.matches("--private").count(), 1, "{text}");
        let hint = "Private values, a cause among them, are shown as their shape; --private shows them.\n";
        assert!(text.ends_with(hint), "{text}");
        assert!(
            !failures(Sight::Private, cause).contains("--private"),
            "nothing more to show"
        );
    }
    let text = failures(Sight::Plain, "disk full");
    assert!(!text.contains("--private"), "{text}");
}

#[test]
fn text_of_the_logs_moves_no_terminal() {
    let evil = "a\u{1b}[2J\nb\u{202e}";
    let text = written(Wanted::Why, |answer| {
        let line = with_field(error("19:33:05", evil, evil), evil, evil);
        answer.failures = vec![Failure {
            kind: line.kind(),
            line: line.clone(),
            count: Count::new(1),
            cause: Cause::Named(evil.to_owned()),
            related: vec![linked(line, Link::Field(evil.to_owned()))],
        }];
        answer.gaps = vec![Gap::Unreadable {
            what: evil.to_owned(),
            why: evil.to_owned(),
        }];
    });
    assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text:?}");
    assert!(text.contains("a\\u{1b}[2J\\nb\\u{202e}"), "{text}");
}

#[test]
fn a_row_breaks_between_words_and_never_in_a_time_or_name() {
    let mut question = question(Wanted::Lines {
        order: Order::Oldest,
        fold: false,
    });
    question.window.from = on("2026-12-10", "00:00:00");
    let mut answer = empty(&question);
    let message = "one two three four five six seven eight nine ten";
    answer.lines = vec![error("19:33:05", "backupd", message)];
    let whole = written_in(&question, &answer, None);
    for width in 1..120 {
        let text = written_in(&question, &answer, Some(width));
        assert!(text.contains("12 Dec 19:33:05.000"), "{width}: {text}");
        assert!(text.contains("10 Dec 2026 00:00:00"), "{width}: {text}");
        assert!(text.contains("backupd:"), "{width}: {text}");
        let words = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(words(&text), words(&whole), "nothing is lost at {width}");
        if width >= 40 {
            assert!(
                text.lines().all(|l| l.trim_end().chars().count() <= width),
                "{width}: {text}"
            );
        }
    }
}

#[test]
fn a_line_shows_the_fields_its_message_lacks_and_its_repeats() {
    let text = written(LINES, |answer| {
        let mut line = with_field(error("19:33:05", "backupd", "job 42 failed"), "job", "42");
        line.kind = "job {job} failed".to_owned();
        let mut line = with_field(with_field(line, "disk", "a b"), "note", "");
        line.repeats = Some(Repeats {
            count: Count::new(12),
            last: at("19:35:00"),
        });
        answer.lines = vec![line];
    });
    let expected = "backupd: job 42 failed disk=\"a b\" note=\"\" 12 times up to 19:35:00.000\n";
    assert!(text.contains(expected), "{text}");
}

#[test]
fn several_pcs_are_named_with_their_programs() {
    let text = written(LINES, |answer| {
        answer.hosts.push("south".to_owned());
        answer.lines = vec![error("19:33:05", "backupd", "x")];
    });
    assert!(text.contains("north/backupd: x"), "{text}");
}

#[test]
fn a_run_says_how_it_ended() {
    let run = |end: RunEnd, last: Option<Utc>| {
        written(Wanted::Runs, |answer| {
            let line = error("19:33:05", "backupd", "last words");
            answer.runs = vec![RunInfo {
                place: line.place.clone(),
                version: "1.4.0".to_owned(),
                started: at("19:30:00"),
                end,
                last,
                last_lines: vec![line],
                threads: Vec::new(),
                lanes: None,
            }];
        })
    };
    let text = run(RunEnd::Killed, Some(at("19:33:05")));
    in_order(
        &text,
        &[
            "1 run from",
            "backupd 1.4.0 started 19:30:00.000, stopped without an end",
            "19:33:05.000",
            "last words",
        ],
    );
    assert!(run(RunEnd::Finished, None).contains("finished, no record"), "finished");
    assert!(run(RunEnd::Running, None).contains("still running"), "running");
}

/// The answer about a run with `used` lanes of at most `max`, one of them given.
fn lanes_of(used: u64, max: Option<u32>) -> String {
    written(Wanted::Lanes, |answer| {
        answer.runs = vec![RunInfo {
            place: error("19:33:05", "backupd", "x").place,
            version: "1.4.0".to_owned(),
            started: at("19:30:00"),
            end: RunEnd::Running,
            last: None,
            last_lines: Vec::new(),
            threads: Vec::new(),
            lanes: Some(LanesUse {
                used: Count::new(used),
                max: max.map(Count::new),
                lanes: vec![LaneUse {
                    thread: "wor\u{1b}[2Jker".to_owned(),
                    depth: 3,
                    records: Count::new(12),
                    first: Some(at("19:31:00")),
                    last: Some(at("19:32:00")),
                }],
            }),
        }];
    })
}

#[test]
fn lanes_come_with_their_thread_and_first_and_last_mark() {
    let text = lanes_of(3, Some(4096));
    in_order(
        &text,
        &[
            "1 run",
            "backupd",
            "3 of 4096 lanes used",
            "depth 3",
            "19:31:00.000",
            "19:32:00.000",
            "12 marks",
        ],
    );
    assert!(!text.contains('\u{1b}'), "a thread's name is untrusted: {text:?}");
}

#[test]
fn a_run_with_its_lanes_used_up_warns() {
    let text = lanes_of(4096, Some(4096));
    in_order(&text, &["all 4096 lanes used", "a record that needs one more is lost"]);
    assert!(!lanes_of(4095, Some(4096)).contains("is lost"));
}

#[test]
fn a_run_without_a_saved_limit_says_so() {
    let text = lanes_of(1, None);
    in_order(&text, &["1 lane used", "the run does not say how many it may have"]);
}

#[test]
fn bursts_past_the_limit_name_all() {
    let bursts: Vec<Burst> = (0..7)
        .map(|minute| Burst {
            first: at(&format!("19:3{minute}:00")),
            last: at(&format!("19:3{minute}:30")),
            count: Count::new(9),
        })
        .collect();
    let kind = error("19:33:05", "backupd", "upload failed").kind();
    let mut question = question(Wanted::History);
    let mut answer = empty(&question);
    answer.history = vec![History {
        kind,
        place: error("19:33:05", "backupd", "upload failed").place,
        since: Since::AtLeast(at("19:30:00")),
        last: at("19:36:30"),
        count: Count::new(63),
        pace: Pace::Bursts(bursts),
    }];
    let text = written_in(&question, &answer, None);
    in_order(
        &text,
        &[
            "or earlier",
            "2 earlier bursts; --all",
            "19:32:00.000 to 19:32:30.000, 9 errors",
        ],
    );
    question.limits.given_max = Count::new(u32::MAX);
    let text = written_in(&question, &answer, None);
    assert_eq!(text.matches("9 errors").count(), 7, "{text}");
    assert!(!text.contains("--all"), "{text}");
}

#[test]
fn silence_and_slow_requests_read_in_words() {
    let beat = line(at("19:30:00").0, "backupd", Level::Info, "alive");
    let text = written(Wanted::Quiet, |answer| {
        answer.quiet = vec![Quiet {
            kind: beat.kind(),
            place: beat.place.clone(),
            last: beat.at,
            every: Nanos::new(10_000_000_000),
            count: Count::new(120),
        }];
    });
    let expected = "backupd: alive, silent since 19:30:00.000, before that one every 10 s (120 lines)";
    assert!(text.contains(expected), "{text}");

    let text = written(Wanted::Slow, |answer| {
        let span = as_span(beat.clone(), 1, Nanos::new(4_000_000_000), None);
        let share = |kind, ns| Share {
            kind,
            place: span.place.clone(),
            elapsed: Nanos::new(ns),
        };
        answer.slow = vec![Slow {
            shares: vec![share(Some(span.kind()), 3_000_000_000), share(None, 1_000_000_000)],
            line: span.clone(),
        }];
    });
    in_order(
        &text,
        &[
            "alive took 4 s",
            "75 %",
            "3 s backupd: alive",
            "25 %",
            "1 s on the way to backupd",
        ],
    );
}

#[test]
fn losses_and_late_logs_are_told() {
    let place = error("19:33:05", "backupd", "x").place;
    let text = written(LINES, |answer| {
        answer.gaps = vec![
            Gap::Lost {
                place: place.clone(),
                by: LostBy::Buffer,
                count: Count::new(1),
            },
            Gap::BeginsLater {
                place: place.clone(),
                at: at("19:30:00"),
            },
            Gap::Clock {
                host: "north".to_owned(),
                error: None,
            },
        ];
    });
    in_order(
        &text,
        &[
            "backupd lost 1 record: a thread's buffer was full.",
            "begins at 12 Dec 2026 19:30:00;",
            "may be off",
        ],
    );
}
