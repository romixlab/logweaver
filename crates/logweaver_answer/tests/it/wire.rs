//! Questions and answers written and read back.

use logweaver_answer::{
    About, Answer, Cause, Failure, Field, FieldIs, Gap, Kind, Limits, Line, Link, Linked, Order, Place, Question,
    Shown, Sight, SourceKind, Utc, Wanted, Window,
};
use logweaver_core::{Level, TraceId};
use shrink_wrap::prelude::*;

const WINDOW: Window = Window {
    from: Utc(0),
    to: Utc(1_000),
};

fn line(message: &str) -> Line {
    Line {
        at: Utc(7),
        error: None,
        place: Place {
            host: "north".to_owned(),
            unit: "app".to_owned(),
            source: SourceKind::Run,
            run: "1".to_owned(),
        },
        level: Level::Error,
        target: "app::units".to_owned(),
        kind: "unit {unit} failed".to_owned(),
        message: message.to_owned(),
        fields: vec![Field {
            name: "path".to_owned(),
            value: Shown::Hidden("<text, 6 bytes>".to_owned()),
        }],
        thread: "main".to_owned(),
        trace: Some(TraceId([7; 16])),
        span: None,
        parent: None,
        elapsed: None,
        repeats: None,
    }
}

#[test]
fn a_question_reads_back() {
    let question = Question {
        window: WINDOW,
        at: Some(Utc(5)),
        about: About {
            units: vec!["app".to_owned()],
            level: Some(Level::Warn),
            fields: vec![FieldIs {
                name: "request".to_owned(),
                value: "7".to_owned(),
            }],
            ..About::default()
        },
        wanted: Wanted::Lines {
            order: Order::Newest,
            fold: true,
        },
        limits: Limits::default(),
    };
    let bytes = question.to_ww_bytes_owned().unwrap();
    assert_eq!(Question::from_ww_bytes_owned(&bytes).unwrap(), question);
}

#[test]
fn an_answer_reads_back() {
    let error = line("unit 7 failed");
    let mut answer = Answer::empty("north", WINDOW, Sight::Plain);
    answer.failures.push(Failure {
        kind: Kind {
            unit: "app".to_owned(),
            target: "app::units".to_owned(),
            text: "unit {unit} failed".to_owned(),
        },
        line: error.clone(),
        count: exact_units::Count::new(3),
        cause: Cause::Earlier(Linked {
            line: line("connection refused"),
            by: Link::Field("request".to_owned()),
        }),
        related: Vec::new(),
    });
    answer.gaps.push(Gap::HostSilent {
        host: "south".to_owned(),
        why: "timed out".to_owned(),
    });
    assert_eq!(answer.failures.first().unwrap().kind, error.kind());
    assert_eq!(error.field("path"), None, "a hidden value is not given");
    let bytes = answer.to_ww_bytes_owned().unwrap();
    assert_eq!(Answer::from_ww_bytes_owned(&bytes).unwrap(), answer);
}
