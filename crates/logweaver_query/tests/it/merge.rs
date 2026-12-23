//! Answers of several PCs put together: made by hand, so each rule has a case.

use exact_units::{Count, Nanos};
use logweaver_answer::{
    About, Answer, Beside, Cause, Change, Failure, Gap, History, Limits, Line, Link, Linked, Order, Pace, Question,
    Quiet, RunEnd, RunInfo, Share, Sight, Since, Slow, Utc, Wanted, Window,
};
use logweaver_core::Level;
use logweaver_query::fakes::{as_span, in_trace, line, with_field};
use logweaver_query::merge::{Reply, merge};
use logweaver_query::why::RELATED_MAX;

const WINDOW: Window = Window {
    from: Utc(0),
    to: Utc(1_000_000),
};

fn question(wanted: Wanted, given_max: u32) -> Question {
    Question {
        window: WINDOW,
        at: None,
        about: About::default(),
        wanted,
        limits: Limits {
            given_max: Count::new(given_max),
            ..Limits::default()
        },
    }
}

fn lines_question(order: Order, given_max: u32) -> Question {
    question(Wanted::Lines { order, fold: false }, given_max)
}

fn answer(host: &str) -> Answer {
    Answer::empty(host, WINDOW, Sight::Private)
}

/// A line of `host`.
fn on(host: &str, at: i64, message: &str) -> Line {
    let mut line = line(at, "mailer", Level::Error, message);
    line.place.host = host.to_owned();
    line
}

fn with_lines(host: &str, lines: Vec<Line>) -> Answer {
    Answer { lines, ..answer(host) }
}

fn failure(line: Line, cause: Cause) -> Failure {
    Failure {
        kind: line.kind(),
        line,
        count: Count::new(1),
        cause,
        related: Vec::new(),
    }
}

fn with_failures(host: &str, failures: Vec<Failure>) -> Answer {
    Answer {
        failures,
        ..answer(host)
    }
}

fn merged(question: &Question, answers: Vec<Answer>) -> Answer {
    merge(
        question,
        answers.into_iter().map(|a| Reply::Answer(Box::new(a))).collect(),
    )
}

fn messages<'a>(lines: impl IntoIterator<Item = &'a Line>) -> Vec<&'a str> {
    lines.into_iter().map(|line| line.message.as_str()).collect()
}

fn named(cause: &str) -> Cause {
    Cause::Named(cause.to_owned())
}

fn cut(what: &str, given: u64, of: Option<u64>) -> Gap {
    Gap::Cut {
        what: what.to_owned(),
        given: Count::new(given),
        of: of.map(Count::new),
    }
}

#[test]
fn no_reply_gives_an_empty_answer_of_the_narrowest_sight() {
    let empty = merge(&question(Wanted::Why, 10), Vec::new());
    assert_eq!(empty.hosts, Vec::<String>::new());
    assert_eq!(empty.sight, Sight::Plain);
    assert_eq!(empty.gaps, []);
}

#[test]
fn one_answer_stays_as_it_is() {
    let one = Answer {
        gaps: vec![cut("lines", 2, Some(7))],
        ..with_lines("north", vec![on("north", 1, "a"), on("north", 2, "b")])
    };
    assert_eq!(merged(&lines_question(Order::Oldest, 2), vec![one.clone()]), one);
}

#[test]
fn a_silent_pc_is_a_gap_and_no_host() {
    let replies = vec![
        Reply::Silent {
            host: "south".to_owned(),
            why: "no route".to_owned(),
        },
        Reply::Answer(Box::new(answer("north"))),
    ];
    let all = merge(&question(Wanted::Why, 10), replies);
    assert_eq!(all.hosts, ["north"]);
    assert_eq!(
        all.gaps,
        [Gap::HostSilent {
            host: "south".to_owned(),
            why: "no route".to_owned(),
        }]
    );
}

#[test]
fn the_sight_is_the_narrowest() {
    let ask = question(Wanted::Why, 10);
    let plain = Answer {
        sight: Sight::Plain,
        ..answer("south")
    };
    assert_eq!(merged(&ask, vec![answer("north"), plain]).sight, Sight::Plain);
    assert_eq!(
        merged(&ask, vec![answer("north"), answer("south")]).sight,
        Sight::Private
    );
}

#[test]
fn lines_are_ordered_over_all_pcs_and_the_cut_keeps_the_first() {
    let answers = || {
        vec![
            with_lines("north", vec![on("north", 10, "a"), on("north", 40, "d")]),
            with_lines("south", vec![on("south", 20, "b"), on("south", 30, "c")]),
        ]
    };
    let oldest = merged(&lines_question(Order::Oldest, 3), answers());
    assert_eq!(messages(&oldest.lines), ["a", "b", "c"]);
    assert_eq!(oldest.gaps, [cut("lines", 3, Some(4))]);
    let newest = merged(&lines_question(Order::Newest, 3), answers());
    assert_eq!(messages(&newest.lines), ["d", "c", "b"]);
}

#[test]
fn a_cut_of_a_pc_and_the_cut_of_the_whole_are_one() {
    let north = Answer {
        gaps: vec![cut("lines", 2, Some(5))],
        ..with_lines("north", vec![on("north", 10, "a"), on("north", 20, "b")])
    };
    let south = with_lines("south", vec![on("south", 30, "c")]);
    let all = merged(&lines_question(Order::Oldest, 2), vec![north.clone(), south.clone()]);
    assert_eq!(all.gaps, [cut("lines", 2, Some(6))], "3 not given by north, 1 cut here");
    let uncounted = Answer {
        gaps: vec![cut("lines", 2, None)],
        ..north
    };
    let all = merged(&lines_question(Order::Oldest, 2), vec![uncounted, south]);
    assert_eq!(all.gaps, [cut("lines", 2, None)]);
}

#[test]
fn a_line_two_pcs_hold_is_given_once_and_one_logged_twice_stays() {
    let both = on("north", 10, "a");
    let north = with_lines("north", vec![both.clone(), both.clone()]);
    let south = with_lines("south", vec![both.clone(), on("south", 10, "a")]);
    let all = merged(&lines_question(Order::Oldest, 10), vec![north, south]);
    assert_eq!(all.lines, [both.clone(), both, on("south", 10, "a")]);
}

#[test]
fn a_failure_takes_the_lines_and_the_cause_of_its_trace_from_another_pc() {
    let refused = failure(in_trace(on("north", 50, "refused"), 1), Cause::NotLogged);
    let mut full = failure(in_trace(on("south", 40, "write failed"), 1), named("disk full"));
    full.related = vec![
        Linked {
            line: in_trace(on("south", 30, "opened"), 1),
            by: Link::Trace,
        },
        Linked {
            line: on("south", 35, "elsewhere"),
            by: Link::Time,
        },
    ];
    let all = merged(
        &question(Wanted::Errors, 10),
        vec![
            with_failures("north", vec![refused]),
            with_failures("south", vec![full]),
        ],
    );
    let first = all.failures.first().unwrap();
    assert_eq!(first.line.message, "refused", "the newest first");
    assert_eq!(first.cause, named("disk full"));
    assert_eq!(
        messages(first.related.iter().map(|l| &l.line)),
        ["opened", "write failed"],
        "by time, and nothing of another trace"
    );
    assert_eq!(
        all.failures.last().unwrap().cause,
        named("disk full"),
        "its own cause stays"
    );
}

#[test]
fn a_later_failure_of_the_trace_names_no_cause() {
    let first = failure(in_trace(on("north", 10, "write failed"), 1), Cause::NotLogged);
    let effect = failure(in_trace(on("south", 20, "call failed"), 1), named("north answered 500"));
    let all = merged(
        &question(Wanted::Errors, 10),
        vec![
            with_failures("north", vec![first]),
            with_failures("south", vec![effect]),
        ],
    );
    assert_eq!(all.failures.last().unwrap().cause, Cause::NotLogged);
}

#[test]
fn what_its_own_pc_refused_as_the_cause_stays_refused() {
    let mut refused = failure(in_trace(on("north", 50, "refused"), 1), Cause::NotLogged);
    refused.related = vec![Linked {
        line: with_field(on("north", 20, "lost a peer"), "turn", "7"),
        by: Link::Field("session".to_owned()),
    }];
    let ask = question(Wanted::Errors, 10);
    let alone = with_failures("north", vec![refused.clone()]);
    let all = merged(&ask, vec![alone.clone()]);
    assert_eq!(all.failures, [refused.clone()], "one answer stays as it is");

    let south = with_lines("south", vec![in_trace(on("south", 40, "disk full"), 1)]);
    let all = merged(&ask, vec![alone, south]);
    let cause = &all.failures.first().unwrap().cause;
    assert!(
        matches!(cause, Cause::Earlier(linked) if linked.line.message == "disk full"),
        "only what another PC adds is judged: {cause:?}"
    );
}

#[test]
fn a_line_of_another_turn_is_no_cause() {
    let own = with_field(in_trace(on("north", 50, "refused"), 1), "turn", "8");
    let other = with_field(in_trace(on("south", 40, "write failed"), 1), "turn", "7");
    let north = with_failures("north", vec![failure(own, Cause::NotLogged)]);
    let ask = question(Wanted::Errors, 10);
    let told = [
        with_lines("south", vec![other.clone()]),
        with_failures("south", vec![failure(other, named("disk full"))]),
    ];
    for south in told {
        let all = merged(&ask, vec![north.clone(), south]);
        let first = all.failures.first().unwrap();
        assert_eq!(first.cause, Cause::NotLogged);
        assert_eq!(
            messages(first.related.iter().map(|l| &l.line)),
            ["write failed"],
            "shown"
        );
    }
}

#[test]
fn a_line_the_clocks_do_not_put_before_the_failure_is_no_cause() {
    let cause_at_error = |error: Option<u64>| {
        let mut before = in_trace(on("south", 40, "write failed"), 1);
        before.error = error.map(Nanos::new);
        let mut own = in_trace(on("north", 50, "refused"), 1);
        own.error = Some(Nanos::new(4));
        let north = with_failures("north", vec![failure(own, Cause::NotLogged)]);
        let south = with_failures("south", vec![failure(before, named("disk full"))]);
        let all = merged(&question(Wanted::Errors, 10), vec![north, south]);
        all.failures.first().unwrap().cause.clone()
    };
    assert_eq!(cause_at_error(Some(5)), named("disk full"));
    assert_eq!(cause_at_error(Some(6)), Cause::NotLogged, "both errors count");
    assert_eq!(cause_at_error(None), Cause::NotLogged);
}

#[test]
fn the_cut_of_the_related_lines_hides_no_cause() {
    let north = with_failures(
        "north",
        vec![failure(in_trace(on("north", 5_000, "refused"), 1), Cause::NotLogged)],
    );
    let step = |at| {
        let mut step = in_trace(on("south", at, "step"), 1);
        step.level = Level::Info;
        step
    };
    let count = i64::try_from(RELATED_MAX).unwrap() + 5;
    let mut lines: Vec<Line> = (0..count).map(step).collect();
    lines.push(in_trace(on("south", count, "disk full"), 1));
    let all = merged(
        &question(Wanted::Errors, 1_000),
        vec![north, with_lines("south", lines)],
    );
    let first = all.failures.first().unwrap();
    assert!(matches!(&first.cause, Cause::Earlier(linked) if linked.line.message == "disk full"));
    assert_eq!(first.related.len(), RELATED_MAX);
    let shown = messages(first.related.iter().map(|l| &l.line));
    assert_eq!(shown.last(), Some(&"disk full"), "the trouble is kept, and the nearest");
}

#[test]
fn failures_of_different_traces_and_without_one_do_not_join() {
    let answers = |a: Line, b: Line| {
        vec![
            with_failures("north", vec![failure(a, Cause::NotLogged)]),
            with_failures("south", vec![failure(b, named("disk full"))]),
        ]
    };
    let ask = question(Wanted::Errors, 10);
    let other = merged(
        &ask,
        answers(in_trace(on("north", 50, "a"), 1), in_trace(on("south", 40, "b"), 2)),
    );
    let none = merged(&ask, answers(on("north", 50, "a"), on("south", 40, "b")));
    for all in [other, none] {
        let first = all.failures.first().unwrap();
        assert_eq!((&first.cause, first.related.len()), (&Cause::NotLogged, 0));
    }
}

#[test]
fn a_failure_two_pcs_hold_is_one_with_the_lines_of_both() {
    let shared = on("north", 50, "refused");
    let linked = |at, message: &str| Linked {
        line: on("north", at, message),
        by: Link::Field("job".to_owned()),
    };
    let mut a = failure(shared.clone(), Cause::NotLogged);
    a.related = vec![linked(20, "queued")];
    let mut b = failure(shared, named("disk full"));
    b.related = vec![linked(10, "made"), linked(20, "queued")];
    let all = merged(
        &question(Wanted::Errors, 10),
        vec![with_failures("north", vec![a]), with_failures("south", vec![b])],
    );
    assert_eq!(all.failures.len(), 1);
    let only = all.failures.first().unwrap();
    assert_eq!(only.cause, named("disk full"));
    assert_eq!(messages(only.related.iter().map(|l| &l.line)), ["made", "queued"]);
}

#[test]
fn the_lines_a_failure_takes_have_a_limit() {
    let north = with_failures(
        "north",
        vec![failure(in_trace(on("north", 5_000, "refused"), 1), named("full"))],
    );
    let count = i64::try_from(RELATED_MAX).unwrap() + 5;
    let lines = (0..count).map(|at| in_trace(on("south", at, "step"), 1)).collect();
    let all = merged(
        &question(Wanted::Errors, 1_000),
        vec![north, with_lines("south", lines)],
    );
    assert_eq!(all.failures.first().unwrap().related.len(), RELATED_MAX);
    let max = u64::try_from(RELATED_MAX).unwrap();
    assert!(all.gaps.contains(&cut("related lines", max, Some(max + 5))));
}

#[test]
fn the_failure_nearest_to_the_moment_comes_first() {
    let mut ask = question(Wanted::Errors, 10);
    let answers = || {
        vec![
            with_failures("north", vec![failure(on("north", 100, "a"), named("x"))]),
            with_failures(
                "south",
                vec![
                    failure(on("south", 60, "b"), named("x")),
                    failure(on("south", 40, "c"), named("x")),
                ],
            ),
        ]
    };
    let shown = |all: &Answer| all.failures.iter().map(|f| f.line.message.clone()).collect::<Vec<_>>();
    assert_eq!(shown(&merged(&ask, answers())), ["a", "b", "c"], "else the newest");
    ask.at = Some(Utc(50));
    assert_eq!(
        shown(&merged(&ask, answers())),
        ["b", "c", "a"],
        "of two as near the newer"
    );
}

#[test]
fn every_other_list_is_in_its_own_order() {
    let run = |host: &str, started| RunInfo {
        place: on(host, 0, "x").place,
        version: "1.0.0".to_owned(),
        started: Utc(started),
        end: RunEnd::Finished,
        last: None,
        last_lines: Vec::new(),
        threads: Vec::new(),
        lanes: None,
    };
    let change = |host: &str, at| Change {
        line: on(host, at, "changed"),
        what: "config".to_owned(),
        subject: "limit".to_owned(),
        from: String::new(),
        to: String::new(),
        by: String::new(),
    };
    let beside = |host: &str, first| Beside {
        kind: on(host, 0, "x").kind(),
        place: on(host, 0, "x").place,
        first: Utc(first),
        count: Count::new(1),
    };
    let history = |host: &str, since| History {
        kind: on(host, 0, host).kind(),
        place: on(host, 0, host).place,
        since,
        last: Utc(90),
        count: Count::new(1),
        pace: Pace::Few,
    };
    let quiet = |host: &str, last| Quiet {
        kind: on(host, 0, "x").kind(),
        place: on(host, 0, "x").place,
        last: Utc(last),
        every: Nanos::new(1),
        count: Count::new(5),
    };
    let slow = |host: &str, elapsed| Slow {
        line: as_span(on(host, 0, "request"), 1, Nanos::new(elapsed), None),
        shares: Vec::new(),
    };
    let north = Answer {
        runs: vec![run("north", 20)],
        changes: vec![change("north", 100)],
        beside: vec![beside("north", 20)],
        history: vec![history("north", Since::AtLeast(Utc(20)))],
        quiet: vec![quiet("north", 20)],
        slow: vec![slow("north", 5)],
        ..answer("north")
    };
    let south = Answer {
        runs: vec![run("south", 10)],
        changes: vec![change("south", 200)],
        beside: vec![beside("south", 10)],
        history: vec![history("south", Since::Exactly(Utc(10)))],
        quiet: vec![quiet("south", 10)],
        slow: vec![slow("south", 9)],
        ..answer("south")
    };
    let all = merged(&question(Wanted::Why, 10), vec![north.clone(), south.clone()]);
    assert_eq!(all.runs, [run("south", 10), run("north", 20)], "by start");
    assert_eq!(
        all.changes,
        [change("south", 200), change("north", 100)],
        "newest first"
    );
    assert_eq!(all.beside, [beside("south", 10), beside("north", 20)], "by time");
    assert_eq!(
        all.history,
        [south.history, north.history].concat(),
        "oldest beginning first"
    );
    assert_eq!(
        all.quiet,
        [quiet("south", 10), quiet("north", 20)],
        "longest silent first"
    );
    assert_eq!(all.slow, [slow("south", 9), slow("north", 5)], "slowest first");
    assert_eq!(all.gaps, []);
}

/// A request of `host` in trace 1, all its time its own.
fn request(host: &str, span: u8, elapsed: u64, parent: Option<u8>) -> Slow {
    let line = in_trace(as_span(on(host, 0, "request"), span, Nanos::new(elapsed), parent), 1);
    Slow {
        shares: vec![own_share(&line, elapsed)],
        line,
    }
}

fn own_share(line: &Line, elapsed: u64) -> Share {
    Share {
        kind: Some(line.kind()),
        place: line.place.clone(),
        elapsed: Nanos::new(elapsed),
    }
}

/// The one request of the answers of three PCs, each with one of `requests`.
fn joined_request(requests: [Slow; 3]) -> Vec<Slow> {
    let answers = requests.map(|slow| Answer {
        slow: vec![slow.clone()],
        ..answer(&slow.line.place.host)
    });
    merged(&question(Wanted::Slow, 10), answers.into()).slow
}

#[test]
fn a_request_carried_on_by_other_pcs_is_one() {
    let (north, south, east) = (
        request("north", 1, 100, None),
        request("south", 2, 70, Some(1)),
        request("east", 3, 60, Some(2)),
    );
    let whole = Slow {
        line: north.line.clone(),
        shares: vec![
            own_share(&east.line, 60),
            own_share(&north.line, 30),
            own_share(&south.line, 10),
        ],
    };
    let orders = [[north.clone(), south.clone(), east.clone()], [east, south, north]];
    for order in orders {
        assert_eq!(joined_request(order), std::slice::from_ref(&whole));
    }
}

#[test]
fn parts_of_a_request_get_no_more_than_the_callers_own_time() {
    let north = request("north", 1, 100, None);
    let south = request("south", 2, 70, Some(1));
    let east = request("east", 3, 60, Some(1));
    let one = joined_request([north, south, east]);
    assert_eq!(one.len(), 1, "both ran at once");
    let shares = one.first().unwrap().shares.iter();
    assert_eq!(shares.map(|share| share.elapsed.get()).sum::<u64>(), 100);
}

#[test]
fn requests_no_listed_request_of_another_pc_called_stay() {
    let north = request("north", 1, 100, None);
    let mut other_trace = request("south", 2, 70, Some(1));
    other_trace.line = in_trace(other_trace.line, 2);
    let unknown_caller = request("east", 3, 60, Some(9));
    let all = [north, other_trace, unknown_caller];
    assert_eq!(joined_request(all.clone()), all);

    let circle = [
        request("north", 1, 100, Some(3)),
        request("south", 2, 70, Some(1)),
        request("east", 3, 60, Some(2)),
    ];
    assert_eq!(joined_request(circle.clone()), circle);
}

#[test]
fn what_failed_far_from_the_first_failure_of_all_is_not_beside_it() {
    let near = logweaver_query::beside::NEAR.get();
    let beside = |first| Beside {
        kind: on("south", 0, "x").kind(),
        place: on("south", 0, "x").place,
        first: Utc(first),
        count: Count::new(1),
    };
    let at = 10 * near;
    let north = with_failures("north", vec![failure(on("north", at, "refused"), named("x"))]);
    let south = Answer {
        beside: vec![beside(at - near - 1), beside(at - near)],
        ..answer("south")
    };
    let all = merged(&question(Wanted::Why, 10), vec![north, south]);
    assert_eq!(all.beside, [beside(at - near)]);
}

#[test]
fn a_clock_too_far_off_to_order_two_pcs_lines_is_named_once() {
    let mut late = on("south", 12, "b");
    late.error = Some(Nanos::new(100));
    let south = Answer {
        gaps: vec![Gap::Clock {
            host: "south".to_owned(),
            error: Some(Nanos::new(30)),
        }],
        ..with_lines("south", vec![late])
    };
    let north = with_lines("north", vec![on("north", 10, "a")]);
    let all = merged(&lines_question(Order::Oldest, 10), vec![north, south]);
    assert_eq!(
        all.gaps,
        [Gap::Clock {
            host: "south".to_owned(),
            error: Some(Nanos::new(100)),
        }]
    );
}

#[test]
fn a_gap_two_pcs_name_alike_is_said_once() {
    let gap = Gap::Unreadable {
        what: "the question".to_owned(),
        why: "unknown".to_owned(),
    };
    let with_gap = |host| Answer {
        gaps: vec![gap.clone()],
        ..answer(host)
    };
    let all = merged(&question(Wanted::Why, 10), vec![with_gap("north"), with_gap("south")]);
    assert_eq!(all.gaps, [gap]);
}
