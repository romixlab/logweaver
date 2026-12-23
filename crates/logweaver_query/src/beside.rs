//! What else failed at the time of a failure, in other programs.

use std::collections::BTreeMap;

use exact_units::{Count, Nanos};
use logweaver_answer::{Answer, Beside, Kind, Place, Question};

use crate::ask::Desk;
use crate::journal::{may_mix, mixed};
use crate::why::{Errors, Ties, around, cut, matters};

/// How near in time another failure counts as beside: 2 minutes on each side.
pub const NEAR: Nanos<i64> = Nanos::new(120 * 1_000_000_000);

/// Kinds of failure kept for one answer; past it a new kind is left out, which the answer says.
const BESIDE_MAX: usize = 1000;

/// Fills the kinds of failure of other programs within [`NEAR`] of the answer's first failure, by time. They are
/// linked by time alone, and say so by standing here and not among the failure's lines. A program that starts again
/// and again stands once. Without a failure it fills none.
pub(crate) fn beside(desk: Desk<'_>, question: &Question, errors: &Errors, answer: &mut Answer) {
    let Some(failure) = answer.failures.first() else {
        return;
    };
    let ties = Ties::of(failure);
    let window = around(failure.line.at, NEAR, NEAR);
    let mut found: BTreeMap<(Kind, Place), Beside> = BTreeMap::new();
    let mut more = false;
    let gaps = errors.near(desk, question, window, &mut |line| {
        if line.place.unit == failure.line.place.unit || ties.hold(&line) {
            return;
        }
        let mut place = line.place.clone();
        place.run.clear();
        let key = (line.kind(), place);
        if let Some(beside) = found.get_mut(&key) {
            if line.at < beside.first {
                beside.first = line.at;
                beside.place = line.place;
            }
            beside.count = Count::new(beside.count.get().saturating_add(1));
        } else if found.len() < BESIDE_MAX {
            let beside = Beside {
                kind: line.kind(),
                place: line.place,
                first: line.at,
                count: Count::new(1),
            };
            found.insert(key, beside);
        } else {
            more = true;
        }
    });
    if found
        .values()
        .any(|b| b.count.get() > 1 && may_mix(&b.kind, b.place.source))
    {
        answer.gaps.push(mixed());
    }
    let mut found: Vec<Beside> = found.into_values().collect();
    found.sort_by_key(|b| b.first);
    answer
        .gaps
        .extend(gaps.into_iter().filter(|gap| matters(question, gap)));
    if more {
        answer.gaps.push(cut("other failures", found.len(), None));
    }
    answer.beside = found;
}
