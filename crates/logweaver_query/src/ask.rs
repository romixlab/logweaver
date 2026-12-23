//! A question answered from the sources of one PC.

use exact_units::{Bytes, Count};
use logweaver_answer::{Answer, Cause, Gap, Line, Order, Question, Shown, Sight, Utc, Wanted};

use crate::source::{Scan, Source, lines};
use crate::{beside, changes, fold, history, quiet, slow, why};

/// What answers a question: the sources of a PC, who asks and what time it is.
#[derive(Clone, Copy)]
pub struct Desk<'a> {
    /// The PC's name.
    pub host: &'a str,
    /// Its sources.
    pub sources: &'a [&'a dyn Source],
    /// What the asker may see: decided by whoever runs the question, never by the question.
    pub sight: Sight,
    /// The time now, given so that an answer can be made again.
    pub now: Utc,
}

/// Answers `question` from the sources of `desk`.
///
/// It never fails: what could not be read is a gap of the answer.
pub fn ask(desk: Desk<'_>, question: &Question) -> Answer {
    let mut answer = Answer::empty(desk.host, question.window, desk.sight);
    match question.wanted {
        Wanted::Why => {
            let errors = why::Errors::read(desk, question, &mut answer);
            why::failures(desk, question, &errors, &mut answer);
            changes::changes(desk, question, &mut answer);
            beside::beside(desk, question, &errors, &mut answer);
            history::history(desk, question, &errors, &mut answer);
        }
        Wanted::Lines { order, fold } => wanted_lines(desk, question, order, fold, &mut answer),
        Wanted::Errors => {
            let errors = why::Errors::read(desk, question, &mut answer);
            why::failures(desk, question, &errors, &mut answer);
        }
        Wanted::Runs => {
            for source in desk.sources {
                let (runs, gaps) = source.runs(question.window, &question.about, desk.sight);
                answer.runs.extend(runs);
                answer.gaps.extend(gaps);
            }
            answer.runs.sort_by_key(|run| run.started);
        }
        Wanted::Lanes => {
            for source in desk.sources {
                let (runs, gaps) = source.lanes(question.window, &question.about);
                answer.runs.extend(runs);
                answer.gaps.extend(gaps);
            }
            answer.runs.sort_by_key(|run| run.started);
        }
        Wanted::Changes => changes::changes(desk, question, &mut answer),
        Wanted::History => {
            let errors = why::Errors::read(desk, question, &mut answer);
            history::history(desk, question, &errors, &mut answer);
        }
        Wanted::Quiet => quiet::quiet(desk, question, &mut answer),
        Wanted::Slow => slow::slow(desk, question, &mut answer),
        Wanted::Unknown(_) => answer.gaps.push(Gap::Unreadable {
            what: "the question".to_owned(),
            why: "it asks for something this version does not know".to_owned(),
        }),
    }
    finish(question, &mut answer);
    answer
}

fn wanted_lines(desk: Desk<'_>, question: &Question, order: Order, fold: bool, answer: &mut Answer) {
    let scan = Scan {
        window: question.window,
        about: &question.about,
        sight: desk.sight,
        order,
        read_max: question.limits.read_max,
    };
    if fold {
        fold::folded(desk.sources, scan, question.limits, answer);
        return;
    }
    let max = Count::new(u64::from(question.limits.given_max.get()));
    let (found, gaps) = lines(desk.sources, scan, max);
    answer.lines = found;
    answer.gaps.extend(gaps);
}

/// Cuts each list and each text to the question's limits and names the cuts, and drops gaps said twice.
fn finish(question: &Question, answer: &mut Answer) {
    let max = usize::try_from(question.limits.given_max.get()).unwrap_or(usize::MAX);
    let mut cuts = Vec::new();
    let mut cut = |what: &str, len: usize| {
        if len > max {
            cuts.push(Gap::Cut {
                what: what.to_owned(),
                given: Count::new(u64::try_from(max).unwrap_or(u64::MAX)),
                of: Some(Count::new(u64::try_from(len).unwrap_or(u64::MAX))),
            });
        }
    };
    cut("failures", answer.failures.len());
    cut("runs", answer.runs.len());
    cut("changes", answer.changes.len());
    cut("other failures", answer.beside.len());
    cut("histories", answer.history.len());
    cut("silent lines", answer.quiet.len());
    cut("slow requests", answer.slow.len());
    answer.failures.truncate(max);
    answer.runs.truncate(max);
    answer.changes.truncate(max);
    answer.beside.truncate(max);
    answer.history.truncate(max);
    answer.quiet.truncate(max);
    answer.slow.truncate(max);
    cuts.extend(cut_lanes(answer, max));
    shorten(answer, question.limits.text_max);
    let mut gaps: Vec<Gap> = Vec::new();
    for gap in answer.gaps.drain(..).chain(cuts) {
        if !gaps.contains(&gap) {
            gaps.push(gap);
        }
    }
    answer.gaps = gaps;
}

/// Cuts the lanes of each run to `max`; the cut, if any, over all runs.
fn cut_lanes(answer: &mut Answer, max: usize) -> Option<Gap> {
    let (mut given, mut of) = (0_usize, 0_usize);
    for lanes in answer.runs.iter_mut().filter_map(|run| run.lanes.as_mut()) {
        of = of.saturating_add(lanes.lanes.len());
        lanes.lanes.truncate(max);
        given = given.saturating_add(lanes.lanes.len());
    }
    (given < of).then(|| Gap::Cut {
        what: "lanes".to_owned(),
        given: Count::new(u64::try_from(given).unwrap_or(u64::MAX)),
        of: Some(Count::new(u64::try_from(of).unwrap_or(u64::MAX))),
    })
}

/// Cuts the texts of the answer that hold more than `max` bytes; each one cut ends in `…`.
fn shorten(answer: &mut Answer, max: Bytes<u32>) {
    let max = usize::try_from(max.get()).unwrap_or(usize::MAX);
    for failure in &mut answer.failures {
        shorten_line(&mut failure.line, max);
        for linked in &mut failure.related {
            shorten_line(&mut linked.line, max);
        }
        match &mut failure.cause {
            Cause::Named(text) => shorten_text(text, max),
            Cause::Earlier(linked) => shorten_line(&mut linked.line, max),
            _ => {}
        }
    }
    for change in &mut answer.changes {
        shorten_line(&mut change.line, max);
        for text in [&mut change.subject, &mut change.from, &mut change.to, &mut change.by] {
            shorten_text(text, max);
        }
    }
    let last_lines = answer.runs.iter_mut().flat_map(|run| &mut run.last_lines);
    let slow = answer.slow.iter_mut().map(|slow| &mut slow.line);
    for line in answer.lines.iter_mut().chain(last_lines).chain(slow) {
        shorten_line(line, max);
    }
    let failed = answer.failures.iter_mut().map(|failure| &mut failure.kind);
    let beside = answer.beside.iter_mut().map(|beside| &mut beside.kind);
    let history = answer.history.iter_mut().map(|history| &mut history.kind);
    let quiet = answer.quiet.iter_mut().map(|quiet| &mut quiet.kind);
    let shares = answer.slow.iter_mut().flat_map(|slow| &mut slow.shares);
    let shares = shares.filter_map(|share| share.kind.as_mut());
    for kind in failed.chain(beside).chain(history).chain(quiet).chain(shares) {
        shorten_text(&mut kind.text, max);
    }
    for gap in &mut answer.gaps {
        if let Gap::Unreadable { why, .. } = gap {
            shorten_text(why, max);
        }
    }
}

fn shorten_line(line: &mut Line, max: usize) {
    shorten_text(&mut line.message, max);
    for field in &mut line.fields {
        if let Shown::Value(text) = &mut field.value {
            shorten_text(text, max);
        }
    }
}

/// Cuts `text` between characters.
fn shorten_text(text: &mut String, max: usize) {
    const MARK: char = '…';
    if text.len() > max {
        text.truncate(text.floor_char_boundary(max.saturating_sub(MARK.len_utf8())));
        text.push(MARK);
    }
}

#[cfg(test)]
mod tests {
    use exact_units::{Bytes, Count};
    use logweaver_answer::{Answer, Beside, Gap, Kind, Place, Sight, SourceKind, Utc, Window};

    use super::{shorten, shorten_text};

    fn cut(text: &str, max: usize) -> String {
        let mut text = text.to_owned();
        shorten_text(&mut text, max);
        text
    }

    #[test]
    fn a_long_text_is_cut_between_characters_and_says_so() {
        assert_eq!(cut("abcdef", 6), "abcdef", "a text of the limit stays whole");
        assert_eq!(cut("abcdefg", 6), "abc…");
        assert_eq!(cut("ab\u{e9}\u{e9}\u{e9}", 6), "ab…", "no character is cut in two");
    }

    #[test]
    fn the_texts_of_kinds_and_gaps_are_cut_too() {
        let window = Window {
            from: Utc(0),
            to: Utc(1),
        };
        let mut answer = Answer::empty("north", window, Sight::Plain);
        answer.beside.push(Beside {
            kind: Kind {
                unit: "app".to_owned(),
                target: "app".to_owned(),
                text: "a long message".to_owned(),
            },
            place: Place {
                host: "north".to_owned(),
                unit: "app".to_owned(),
                source: SourceKind::Journal,
                run: String::new(),
            },
            first: Utc(0),
            count: Count::new(1),
        });
        answer.gaps.push(Gap::Unreadable {
            what: "file".to_owned(),
            why: "a long reason".to_owned(),
        });
        shorten(&mut answer, Bytes::new(9));
        assert_eq!(
            answer.beside.first().map(|beside| beside.kind.text.as_str()),
            Some("a long…")
        );
        assert!(matches!(answer.gaps.first(), Some(Gap::Unreadable { why, .. }) if why == "a long…"));
    }
}
