//! Repeats of a line folded into its first, with a count.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::ControlFlow;

use exact_units::{Count, units};
use logweaver_answer::{Answer, Gap, Kind, Limits, Line, Order, Place, Repeats, Utc};
use logweaver_core::Level;

use crate::source::{Scan, Source};

/// Folds `lines`, in one order, by level, kind and place: an error is never a repeat of a milder line.
///
/// Each kind stays once at the place of its first line in that order, with the count and the time of its last
/// ([`logweaver_answer::Repeats`]). A line that stands alone has none.
pub fn fold(lines: impl IntoIterator<Item = Line>) -> Vec<Line> {
    let mut folds = Folds::new(usize::MAX);
    for line in lines {
        folds.add(line);
    }
    folds.lines
}

/// Fills the answer's lines with those of `scan`, folded while they are read: `limits.given_max` counts folded lines,
/// so a warning repeated 60,000 times takes one place and hides no other line.
///
/// A source is read to its end or to the scan's `read_max`, so the counts of the lines given are whole.
pub(crate) fn folded(sources: &[&dyn Source], scan: Scan<'_>, limits: Limits, answer: &mut Answer) {
    let max = usize::try_from(limits.given_max.get()).unwrap_or(usize::MAX);
    let mut cut = false;
    let mut lines = Vec::new();
    for source in sources {
        // The first `max` kinds of each source hold the first `max` of all
        let mut folds = Folds::new(max);
        answer.gaps.extend(source.scan(scan, &mut |line| {
            folds.add(line);
            ControlFlow::Continue(())
        }));
        cut |= folds.cut;
        lines.append(&mut folds.lines);
    }
    match scan.order {
        Order::Newest => lines.sort_by_key(|line| Reverse(line.at)),
        _ => lines.sort_by_key(|line| line.at),
    }
    let mut lines = fold(lines);
    cut |= lines.len() > max;
    lines.truncate(max);
    if cut {
        answer.gaps.push(Gap::Cut {
            what: "lines".to_owned(),
            given: Count::new(u64::try_from(lines.len()).unwrap_or(u64::MAX)),
            of: None,
        });
    }
    answer.lines = lines;
}

/// Lines folded so far, the first of each level, kind and place.
struct Folds {
    lines: Vec<Line>,
    /// The place of each kind among `lines`.
    kinds: HashMap<(Level, Kind, Place), usize>,
    /// The place of the line added to last: most repeats follow each other.
    latest: usize,
    /// Kinds kept at most.
    max: usize,
    /// A line of a kind past `max` was left out.
    cut: bool,
}

impl Folds {
    fn new(max: usize) -> Self {
        Self {
            lines: Vec::new(),
            kinds: HashMap::new(),
            latest: 0,
            max,
            cut: false,
        }
    }

    /// Adds `line` to its kind, or keeps it as the first of one.
    fn add(&mut self, line: Line) {
        if let Some(first) = self.lines.get_mut(self.latest).filter(|first| same(first, &line)) {
            repeat(first, &line);
            return;
        }
        let key = (line.level, line.kind(), line.place.clone());
        if let Some(&place) = self.kinds.get(&key) {
            self.latest = place;
            if let Some(first) = self.lines.get_mut(place) {
                repeat(first, &line);
            }
        } else if self.lines.len() < self.max {
            self.latest = self.lines.len();
            self.kinds.insert(key, self.latest);
            self.lines.push(line);
        } else {
            self.cut = true;
        }
    }
}

/// Whether two lines have one level, kind and place: [`Line::kind`] compared without a copy.
fn same(a: &Line, b: &Line) -> bool {
    a.level == b.level && a.place == b.place && a.target == b.target && a.kind == b.kind
}

/// Counts `line`, which may stand for repeats itself, into `first`.
fn repeat(first: &mut Line, line: &Line) {
    let (count, last) = stands_for(first);
    let (more, latest) = stands_for(line);
    let away = |at: Utc| at.0.abs_diff(first.at.0);
    first.repeats = Some(Repeats {
        count: count.saturating_add(more),
        last: if away(latest) > away(last) { latest } else { last },
    });
}

/// How many lines `line` stands for, and the time of the last of them.
fn stands_for(line: &Line) -> (Count<units::Line, u64>, Utc) {
    line.repeats
        .map_or((Count::new(1), line.at), |repeats| (repeats.count, repeats.last))
}

#[cfg(all(test, feature = "fakes"))]
mod tests {
    use logweaver_answer::{About, Sight, Window};
    use logweaver_core::Level;

    use super::*;
    use crate::fakes::{FakeSource, line};

    const WINDOW: Window = Window {
        from: Utc(0),
        to: Utc(1_000_000),
    };

    fn warn(at: i64, message: &str) -> Line {
        line(at, "mailer", Level::Warn, message)
    }

    /// The time, message, count and last time of each line; a line alone counts 0.
    fn told(lines: &[Line]) -> Vec<(i64, &str, u64, i64)> {
        let repeats = |line: &Line| line.repeats.map_or((0, 0), |r| (r.count.get(), r.last.0));
        lines
            .iter()
            .map(|line| (line.at.0, line.message.as_str(), repeats(line).0, repeats(line).1))
            .collect()
    }

    fn asked(sources: &[&dyn Source], order: Order, given_max: u32) -> Answer {
        let about = About::default();
        let limits = Limits {
            given_max: Count::new(given_max),
            ..Limits::default()
        };
        let scan = Scan {
            window: WINDOW,
            about: &about,
            sight: Sight::Plain,
            order,
            read_max: limits.read_max,
        };
        let mut answer = Answer::empty("north", WINDOW, Sight::Plain);
        folded(sources, scan, limits, &mut answer);
        answer
    }

    #[test]
    fn nothing_folds_to_nothing() {
        assert_eq!(fold([]), []);
    }

    #[test]
    fn a_line_alone_has_no_repeats() {
        assert_eq!(fold([warn(1, "late")]), [warn(1, "late")]);
    }

    #[test]
    fn repeats_stay_at_their_first_line() {
        let lines = fold([warn(1, "late"), warn(2, "full"), warn(3, "late"), warn(3, "late")]);
        assert_eq!(told(&lines), [(1, "late", 3, 3), (2, "full", 0, 0)]);
    }

    #[test]
    fn newest_first_ends_at_the_oldest() {
        let lines = fold([warn(9, "late"), warn(4, "late")]);
        assert_eq!(told(&lines), [(9, "late", 2, 4)]);
    }

    #[test]
    fn values_differ_within_one_kind() {
        let mut second = warn(2, "late");
        second.message = "late by 4 s".to_owned();
        assert_eq!(told(&fold([warn(1, "late"), second])), [(1, "late", 2, 2)]);
    }

    #[test]
    fn another_place_or_target_is_not_a_repeat() {
        let mut run = warn(2, "late");
        run.place.run = "2".to_owned();
        let mut target = warn(3, "late");
        target.target = "mailer::queue".to_owned();
        assert_eq!(fold([warn(1, "late"), run, target]).len(), 3);
    }

    #[test]
    fn an_error_does_not_fold_into_a_milder_line_of_its_kind() {
        let error = |at| line(at, "mailer", Level::Error, "late");
        let lines = fold([warn(1, "late"), error(2), warn(3, "late"), error(4)]);
        let levels: Vec<Level> = lines.iter().map(|line| line.level).collect();
        assert_eq!(levels, [Level::Warn, Level::Error]);
        assert_eq!(told(&lines), [(1, "late", 2, 3), (2, "late", 2, 4)]);
    }

    #[test]
    fn folded_lines_fold_again() {
        let once = fold([warn(1, "late"), warn(9, "late")]);
        let lines = fold(once.into_iter().chain([warn(5, "late")]));
        assert_eq!(told(&lines), [(1, "late", 3, 9)], "the last is the farthest");
    }

    #[test]
    fn many_repeats_take_one_place() {
        let mut lines: Vec<Line> = (0..60_000).map(|at| warn(at, "late")).collect();
        lines.push(warn(60_000, "full"));
        let answer = asked(&[&FakeSource::new(lines)], Order::Oldest, 2);
        assert_eq!(
            told(&answer.lines),
            [(0, "late", 60_000, 59_999), (60_000, "full", 0, 0)]
        );
        assert_eq!(answer.gaps, [], "nothing was cut");
    }

    #[test]
    fn a_cut_leaves_the_counts_whole() {
        let source = FakeSource::new(vec![warn(1, "late"), warn(2, "full"), warn(3, "late")]);
        let answer = asked(&[&source], Order::Oldest, 1);
        assert_eq!(told(&answer.lines), [(1, "late", 2, 3)], "read on past the cut");
        let cut = Gap::Cut {
            what: "lines".to_owned(),
            given: Count::new(1),
            of: None,
        };
        assert_eq!(answer.gaps, [cut]);
    }

    #[test]
    fn sources_join_in_the_order_asked() {
        let first = FakeSource::new(vec![warn(1, "late"), warn(8, "late")]);
        let second = FakeSource::new(vec![warn(5, "full"), warn(6, "late")]);
        let oldest = asked(&[&first, &second], Order::Oldest, 10);
        assert_eq!(told(&oldest.lines), [(1, "late", 3, 8), (5, "full", 0, 0)]);
        let newest = asked(&[&first, &second], Order::Newest, 10);
        assert_eq!(told(&newest.lines), [(8, "late", 3, 1), (5, "full", 0, 0)]);
    }
}
