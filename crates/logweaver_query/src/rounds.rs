//! The second round of a question to several PCs: what each failure's trace and ids left on the others.
//!
//! In the first round every PC answers from its own logs, so a failure on one PC does not know that another one refused
//! its call. [`follow_ups`] asks every PC for the lines of the same trace, turn or session. [`merge`](crate::merge)
//! takes the replies of both rounds in one list and links those lines to the failure.

use std::cmp::Reverse;

use logweaver_answer::{About, FieldIs, Gap, Order, Question, Wanted};
use logweaver_core::TraceId;

use crate::merge::{Reply, lines_of};
use crate::why::{LINK_AFTER, LINK_BEFORE, Spans, around, cut};

/// Fields whose value means the same on every PC, in the order they are followed. A counter such as `request` starts
/// anew in each program.
pub const SHARED_FIELDS: [&str; 3] = ["trace_id", "turn", "session"];

/// Questions of one second round.
pub const FOLLOWED_MAX: usize = 8;

/// What to ask every PC that answered the first round.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Round {
    /// The questions, those of the failure nearest to the moment of interest first; none when nothing is to be followed.
    pub questions: Vec<Question>,
    /// Said when there were more than [`FOLLOWED_MAX`].
    pub left: Option<Gap>,
}

/// The second round for the first `replies` to `question`: none unless it asked for failures.
pub fn follow_ups(question: &Question, replies: &[Reply]) -> Round {
    if !matches!(question.wanted, Wanted::Why | Wanted::Errors) {
        return Round::default();
    }
    let answers = replies.iter().filter_map(|reply| match reply {
        Reply::Answer(answer) => Some(answer),
        Reply::Silent { .. } => None,
    });
    let mut failures: Vec<_> = answers.flat_map(|answer| &answer.failures).collect();
    failures.sort_by_key(|failure| {
        let at = failure.line.at;
        (question.at.map_or(0, |asked| at.0.abs_diff(asked.0)), Reverse(at))
    });
    let mut followed: Vec<Id> = Vec::new();
    let mut questions = Vec::new();
    for failure in failures {
        let named = Spans::of(lines_of(failure)).joins(&failure.line).0;
        let shared = |name: &&str| named.iter().find(|join| join.name == *name).cloned();
        let field = SHARED_FIELDS.iter().find_map(shared).map(Id::Field);
        for id in failure.line.trace.map(Id::Trace).into_iter().chain(field) {
            if followed.contains(&id) {
                continue;
            }
            questions.push(Question {
                window: around(failure.line.at, LINK_BEFORE, LINK_AFTER),
                at: Some(failure.line.at),
                about: id.about(),
                wanted: Wanted::Lines {
                    order: Order::Newest,
                    fold: false,
                },
                limits: question.limits,
            });
            followed.push(id);
        }
    }
    let total = questions.len();
    questions.truncate(FOLLOWED_MAX);
    Round {
        left: (total > FOLLOWED_MAX).then(|| cut("traces followed to other PCs", FOLLOWED_MAX, Some(total))),
        questions,
    }
}

/// What the lines of one request have in common on every PC.
#[derive(PartialEq, Eq)]
enum Id {
    Trace(TraceId),
    Field(FieldIs),
}

impl Id {
    fn about(&self) -> About {
        match self {
            Self::Trace(trace) => About {
                trace: Some(*trace),
                ..About::default()
            },
            Self::Field(field) => About {
                fields: vec![field.clone()],
                ..About::default()
            },
        }
    }
}
