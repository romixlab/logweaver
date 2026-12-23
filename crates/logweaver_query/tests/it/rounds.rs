//! The second round of a question to several PCs: what is asked, and how its lines join the failures.

use exact_units::Count;
use logweaver_answer::{
    About, Answer, Cause, Failure, FieldIs, Gap, Limits, Line, Link, Linked, Order, Question, Repeats, Sight, Utc,
    Wanted, Window,
};
use logweaver_core::Level;
use logweaver_query::fakes::{in_trace, line, with_field};
use logweaver_query::merge::{Reply, merge};
use logweaver_query::rounds::{FOLLOWED_MAX, Round, follow_ups};

const WINDOW: Window = Window {
    from: Utc(0),
    to: Utc(1_000_000),
};

fn question(wanted: Wanted) -> Question {
    Question {
        window: WINDOW,
        at: Some(Utc(100)),
        about: About::default(),
        wanted,
        limits: Limits::default(),
    }
}

fn on(host: &str, at: i64, message: &str) -> Line {
    let mut line = line(at, "app", Level::Error, message);
    line.place.host = host.to_owned();
    line
}

fn failed(line: Line) -> Failure {
    Failure {
        kind: line.kind(),
        line,
        count: Count::new(1),
        cause: Cause::NotLogged,
        related: Vec::new(),
    }
}

fn reply(host: &str, failures: Vec<Failure>, lines: Vec<Line>) -> Reply {
    Reply::Answer(Box::new(Answer {
        failures,
        lines,
        ..Answer::empty(host, WINDOW, Sight::Plain)
    }))
}

fn turn(value: &str) -> FieldIs {
    FieldIs {
        name: "turn".to_owned(),
        value: value.to_owned(),
    }
}

#[test]
fn the_trace_and_the_turn_of_a_failure_are_asked_for_nearest_first() {
    let near = in_trace(with_field(on("north", 90, "no answer"), "turn", "t7"), 1);
    let far = with_field(on("south", 500, "refused"), "turn", "t8");
    let first = [
        reply("south", vec![failed(far)], vec![]),
        reply("north", vec![failed(near.clone())], vec![]),
    ];
    let round = follow_ups(&question(Wanted::Why), &first);
    let about: Vec<&About> = round.questions.iter().map(|q| &q.about).collect();
    let of_trace = About {
        trace: near.trace,
        ..About::default()
    };
    let of_turn = |value| About {
        fields: vec![turn(value)],
        ..About::default()
    };
    assert_eq!(about, [&of_trace, &of_turn("t7"), &of_turn("t8")]);
    let asked = round.questions.first().unwrap();
    assert!(asked.window.holds(Utc(90)), "around the failure");
    assert!(matches!(
        asked.wanted,
        Wanted::Lines {
            order: Order::Newest,
            fold: false
        }
    ));
    assert_eq!(round.left, None);
}

#[test]
fn ids_that_count_anew_in_each_program_are_not_followed() {
    let error = with_field(with_field(on("north", 90, "failed"), "request", "7"), "job", "3");
    let round = follow_ups(&question(Wanted::Why), &[reply("north", vec![failed(error)], vec![])]);
    assert_eq!(round, Round::default());
}

#[test]
fn only_a_question_for_failures_has_a_second_round() {
    let error = in_trace(on("north", 90, "failed"), 1);
    let first = [reply("north", vec![failed(error)], vec![])];
    assert_eq!(follow_ups(&question(Wanted::Changes), &first), Round::default());
    assert_eq!(follow_ups(&question(Wanted::Errors), &first).questions.len(), 1);
}

#[test]
fn what_is_not_followed_is_said() {
    let errors = (0..=FOLLOWED_MAX).map(|n| {
        let error = on("north", 90, "failed");
        failed(with_field(error, "turn", &format!("t{n}")))
    });
    let round = follow_ups(&question(Wanted::Why), &[reply("north", errors.collect(), vec![])]);
    assert_eq!(round.questions.len(), FOLLOWED_MAX);
    assert!(matches!(round.left, Some(Gap::Cut { .. })), "{:?}", round.left);
}

#[test]
fn a_line_of_the_same_turn_on_another_pc_is_the_cause() {
    let error = failed(with_field(on("north", 90, "no answer"), "turn", "t7"));
    let refused = with_field(on("south", 60, "the login ran out"), "turn", "t7");
    let other = with_field(on("south", 50, "another turn failed"), "turn", "t8");
    let ask = question(Wanted::Why);
    let all = merge(
        &ask,
        vec![
            reply("north", vec![error], vec![]),
            reply("south", vec![], vec![]),
            reply("south", vec![], vec![other, refused.clone()]),
        ],
    );
    let first = all.failures.first().unwrap();
    assert!(
        matches!(&first.cause, Cause::Earlier(linked) if linked.line == refused && linked.by == Link::Field("turn".to_owned())),
        "{:?}",
        first.cause
    );
    assert_eq!(first.related.len(), 1, "nothing of the other turn");
    assert_eq!(all.lines, [], "the lines are with their failure");
    assert_eq!(all.hosts, ["north", "south"]);
}

#[test]
fn a_line_the_failure_holds_is_not_added_again() {
    let mut error = failed(in_trace(on("north", 90, "no answer"), 1));
    let opened = in_trace(on("north", 60, "opened"), 1);
    let mut folded = opened.clone();
    folded.repeats = Some(Repeats {
        count: Count::new(2),
        last: Utc(70),
    });
    error.related = vec![Linked {
        line: folded,
        by: Link::Trace,
    }];
    let again = Line {
        at: Utc(70),
        ..opened.clone()
    };
    // Another program of the same PC, whose lines another answer holds
    let mut beside = in_trace(on("north", 80, "asked"), 1);
    beside.place.unit = "desk".to_owned();
    let all = merge(
        &question(Wanted::Why),
        vec![
            reply("north", vec![error], vec![]),
            reply("north", vec![], vec![opened, again, beside]),
        ],
    );
    let related = &all.failures.first().unwrap().related;
    let messages: Vec<&str> = related.iter().map(|l| l.line.message.as_str()).collect();
    assert_eq!(messages, ["opened", "asked"]);
}
