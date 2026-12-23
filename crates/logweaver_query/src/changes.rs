//! What changed: the records programs make of it, and units that systemd started, stopped or reloaded.

use std::cmp::Reverse;
use std::ops::ControlFlow;

use exact_units::{Count, Nanos};
use logweaver_answer::{About, Answer, Change, Line, Order, Question, Repeats, Shown, SourceKind, Utc, Wanted};

use crate::ask::Desk;
use crate::journal::SYSTEMD_TARGET;
use crate::source::Scan;
use crate::why::{cut, matters};

/// The target of a record that something changed, with the fields `what`, `subject`, `from`, `to` and `by`.
pub const CHANGED_TARGET: &str = "changed";

/// The target of a record that a program decided something, with the fields `what` and `reason`.
pub const DECIDED_TARGET: &str = "decided";

/// How far before the window changes are looked for: 7 days.
pub const BEFORE: Nanos<i64> = Nanos::new(7 * 86_400 * 1_000_000_000);

/// The jobs of systemd that change a unit when they are done.
const UNIT_JOBS: [&str; 4] = ["start", "stop", "restart", "reload"];

/// What a failed unit changed to.
const FAILED: &str = "failed";

/// Fills the answer's changes: those of the window and, for [`logweaver_answer::Wanted::Why`], of the time before it
/// ([`BEFORE`]), the newest first. They are of every program: a change elsewhere may be the reason.
///
/// A unit that changed to the same state many times stands once: its newest change with the count of all
/// ([`Repeats`]). So a unit that a timer starts never pushes out a change that a program recorded.
pub(crate) fn changes(desk: Desk<'_>, question: &Question, answer: &mut Answer) {
    let mut window = question.window;
    if question.wanted == Wanted::Why {
        window.from = Utc(window.from.0.saturating_sub(BEFORE.get()));
    }
    let about = About {
        targets: vec![CHANGED_TARGET.to_owned(), SYSTEMD_TARGET.to_owned()],
        ..About::default()
    };
    let scan = Scan {
        window,
        about: &about,
        sight: desk.sight,
        order: Order::Newest,
        read_max: question.limits.read_max,
    };
    let max = usize::try_from(question.limits.given_max.get()).unwrap_or(usize::MAX);
    let mut found: Vec<Change> = Vec::new();
    let mut more = false;
    for source in desk.sources {
        let mut taken = 0_usize;
        let gaps = source.scan(scan, &mut |line| {
            let Some(change) = change(&line) else {
                return ControlFlow::Continue(());
            };
            if let Some(newer) = found.iter_mut().find(|c| same_unit_change(c, &change)) {
                repeat(&mut newer.line, change.line.at);
                return ControlFlow::Continue(());
            }
            // The first `max` changes of each source hold the first `max` of all
            if taken >= max {
                more = true;
                return ControlFlow::Break(());
            }
            taken = taken.saturating_add(1);
            found.push(change);
            ControlFlow::Continue(())
        });
        answer
            .gaps
            .extend(gaps.into_iter().filter(|gap| matters(question, gap)));
    }
    found.sort_by_key(|change| Reverse(change.line.at));
    more |= found.len() > max;
    found.truncate(max);
    if more {
        answer.gaps.push(cut("changes", found.len(), None));
    }
    answer.changes = found;
}

/// The change `line` records; `None` when it records none.
pub fn change(line: &Line) -> Option<Change> {
    if of_systemd(line) {
        return unit_change(line);
    }
    if line.target != CHANGED_TARGET || line.place.source == SourceKind::Journal {
        return None;
    }
    Some(Change {
        what: said(line, "what"),
        subject: said(line, "subject"),
        from: said(line, "from"),
        to: said(line, "to"),
        by: said(line, "by"),
        line: line.clone(),
    })
}

/// Whether systemd itself wrote `line` about a unit, or about the PC.
pub(crate) fn of_systemd(line: &Line) -> bool {
    line.place.source == SourceKind::Journal && line.target == SYSTEMD_TARGET
}

/// Whether `line` is systemd's word that a unit failed, at whatever level it says so.
pub(crate) fn unit_failed(line: &Line) -> bool {
    let job = line.field("job_result");
    let unit = line.field("unit_result");
    of_systemd(line) && (job.is_some_and(|r| !matches!(r, "done" | "skipped")) || unit.is_some_and(|r| r != "success"))
}

/// Counts a repeat of `line` at `at`, the time of the last one so far.
fn repeat(line: &mut Line, at: Utc) {
    let count = line.repeats.map_or(1, |r| r.count.get());
    line.repeats = Some(Repeats {
        count: Count::new(count.saturating_add(1)),
        last: at,
    });
}

fn unit_change(line: &Line) -> Option<Change> {
    let to = if unit_failed(line) {
        FAILED
    } else {
        line.field("job_type")
            .filter(|job| UNIT_JOBS.contains(job) && line.field("job_result") == Some("done"))?
    };
    Some(Change {
        what: "unit".to_owned(),
        subject: line.place.unit.clone(),
        from: String::new(),
        to: to.to_owned(),
        by: String::new(),
        line: line.clone(),
    })
}

fn same_unit_change(a: &Change, b: &Change) -> bool {
    of_systemd(&a.line)
        && of_systemd(&b.line)
        && a.line.place.host == b.line.place.host
        && a.subject == b.subject
        && a.to == b.to
}

/// The value of field `name` or its shape; empty when `line` lacks it.
fn said(line: &Line, name: &str) -> String {
    let field = line.fields.iter().find(|f| f.name == name);
    match field.map(|f| &f.value) {
        Some(Shown::Value(text) | Shown::Hidden(text)) => text.clone(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use logweaver_answer::Field;
    use logweaver_core::Level;

    use super::*;
    use crate::fakes::{line, with_field};

    fn systemd(fields: &[(&str, &str)]) -> Line {
        let mut entry = line(5, "backupd", Level::Info, "said by systemd");
        entry.target = SYSTEMD_TARGET.to_owned();
        entry.place.source = SourceKind::Journal;
        fields.iter().fold(entry, |entry, (k, v)| with_field(entry, k, v))
    }

    fn changed() -> Line {
        let mut record = line(5, "installer", Level::Info, "changed");
        record.target = CHANGED_TARGET.to_owned();
        record
    }

    #[test]
    fn a_changed_record_gives_what_it_says() {
        let record = with_field(with_field(changed(), "what", "config"), "subject", "keep");
        let record = with_field(with_field(record, "from", "7"), "to", "30");
        let change = change(&record).unwrap();
        assert_eq!((change.what.as_str(), change.subject.as_str()), ("config", "keep"));
        assert_eq!((change.from.as_str(), change.to.as_str()), ("7", "30"));
        assert_eq!(change.by, "", "the record does not say who");
        assert_eq!(change.line, record, "the line it is from");
    }

    #[test]
    fn a_hidden_value_reads_as_its_shape() {
        let mut record = changed();
        record.fields.push(Field {
            name: "by".to_owned(),
            value: Shown::Hidden("<text, 6 bytes>".to_owned()),
        });
        assert_eq!(change(&record).unwrap().by, "<text, 6 bytes>");
    }

    #[test]
    fn a_decision_and_a_plain_line_change_nothing() {
        let mut decided = with_field(changed(), "what", "renewal");
        decided.target = DECIDED_TARGET.to_owned();
        assert_eq!(change(&decided), None, "a decision is no change");
        assert_eq!(change(&line(5, "mailer", Level::Info, "sent")), None);
        let mut entry = changed();
        entry.place.source = SourceKind::Journal;
        assert_eq!(change(&entry), None, "a program that is named `changed` in the journal");
    }

    #[test]
    fn a_done_job_changes_its_unit() {
        for job in UNIT_JOBS {
            let change = change(&systemd(&[("job_type", job), ("job_result", "done")])).unwrap();
            assert_eq!((change.what.as_str(), change.to.as_str()), ("unit", job));
            assert_eq!(change.subject, "backupd");
        }
        assert_eq!(change(&systemd(&[("job_type", "start")])), None, "not done yet");
        assert_eq!(
            change(&systemd(&[("job_type", "start"), ("job_result", "skipped")])),
            None,
            "a skipped job changes nothing"
        );
        assert_eq!(
            change(&systemd(&[("job_type", "verify-active"), ("job_result", "done")])),
            None,
            "a job that only looks"
        );
        assert_eq!(change(&systemd(&[])), None, "an entry without a job");
    }

    #[test]
    fn a_failed_unit_is_a_change_and_a_failure() {
        let by_job = systemd(&[("job_type", "start"), ("job_result", "timeout")]);
        let by_unit = systemd(&[("unit_result", "exit-code")]);
        for entry in [by_job, by_unit] {
            assert!(unit_failed(&entry), "whatever its level");
            assert_eq!(change(&entry).unwrap().to, FAILED);
        }
        assert!(!unit_failed(&systemd(&[("unit_result", "success")])));
        let mut other = systemd(&[("unit_result", "exit-code")]);
        other.target = "mailer".to_owned();
        assert!(!unit_failed(&other), "not systemd's word");
    }

    #[test]
    fn repeats_count_the_first_line_too() {
        let mut first = line(9, "mailer", Level::Warn, "retry");
        repeat(&mut first, Utc(7));
        repeat(&mut first, Utc(5));
        let repeats = first.repeats.unwrap();
        assert_eq!((repeats.count.get(), repeats.last), (3, Utc(5)));
    }
}
