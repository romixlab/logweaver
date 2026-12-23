//! Repeats of an echoed line: the first few are written, the rest are counted.

use exact_units::{Count, Nanos, Secs, units};
use logweaver_marks::CallsiteId;

use crate::echo::slot;

/// How many lines of one callsite the echo writes before it counts them ([`crate::Echo::repeats`]).
///
/// The run keeps every record; only the echo's output is thinned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeats {
    /// Lines of a callsite written in each period.
    pub first: Count<units::Line, u32>,
    /// The period. At its end one line says how many were not written, when any were.
    pub every: Secs<u32>,
}

impl Default for Repeats {
    /// The first 5 lines of a callsite, then a count a minute.
    fn default() -> Self {
        Self {
            first: Count::new(5),
            every: Secs::new(60),
        }
    }
}

/// The lines counted, not written, of a callsite whose period ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Folded {
    /// The callsite.
    pub(crate) callsite: CallsiteId,
    /// How many.
    pub(crate) lines: Count<units::Line, u64>,
}

/// A callsite's period: when it began, what was written in it and what was counted.
#[derive(Clone, Copy, Debug)]
struct Period {
    callsite: CallsiteId,
    start: Nanos<u64>,
    written: Count<units::Line, u32>,
    /// Lines counted in this period.
    held: Count<units::Line, u64>,
    /// Lines counted in periods that ended and were not given yet.
    owed: Count<units::Line, u64>,
}

impl Period {
    /// The first period of `callsite`, begun at `start`.
    const fn begin(callsite: CallsiteId, start: Nanos<u64>) -> Self {
        Self {
            callsite,
            start,
            written: Count::new(0),
            held: Count::new(0),
            owed: Count::new(0),
        }
    }

    /// Whether the period is over at `at`; a time before its start lies in it.
    const fn over(&self, at: Nanos<u64>, every: Nanos<u64>) -> bool {
        at.get().saturating_sub(self.start.get()) >= every.get()
    }

    /// Every line counted and not given yet.
    const fn counted(&self) -> Count<units::Line, u64> {
        Count::new(self.owed.get().saturating_add(self.held.get()))
    }
}

/// The callsites in a period and their counts, on the clock the records carry.
///
/// A callsite's period begins at its first line, and the next one at its first line after that period's end. It keeps
/// one entry per callsite of the program, so [`logweaver_marks::CALLSITES_MAX`] at most.
#[derive(Debug)]
pub(crate) struct Folding {
    first: Count<units::Line, u32>,
    every: Nanos<u64>,
    /// The callsites' periods, at their id less one.
    periods: Vec<Option<Period>>,
    /// The earliest end of a period with lines counted; `None` when none has any.
    wake: Option<Nanos<u64>>,
    /// The latest time seen: an earlier one says that the clock stepped back.
    last: Nanos<u64>,
}

impl Folding {
    /// No callsite seen yet.
    pub(crate) fn new(rule: Repeats) -> Self {
        Self {
            first: rule.first,
            // Exact: u32::MAX seconds in ns fit a u64
            every: Nanos::new(u64::from(rule.every.get()).saturating_mul(1_000_000_000)),
            periods: Vec::new(),
            wake: None,
            last: Nanos::new(0),
        }
    }

    /// Whether the line of `callsite` at `at` is written; one that is not is counted.
    pub(crate) fn writes(&mut self, callsite: CallsiteId, at: Nanos<u64>) -> bool {
        let Some(index) = slot(callsite) else {
            return true;
        };
        if self.periods.len() <= index {
            self.periods.resize(index.saturating_add(1), None);
        }
        let Some(place) = self.periods.get_mut(index) else {
            return true;
        };
        self.last = self.last.max(at);
        let period = place.get_or_insert(Period::begin(callsite, at));
        if period.over(at, self.every) {
            *period = Period {
                owed: period.counted(),
                ..Period::begin(callsite, at)
            };
        }
        if period.written < self.first {
            period.written = Count::new(period.written.get().saturating_add(1));
            return true;
        }
        period.held = Count::new(period.held.get().saturating_add(1));
        self.wake = Some(sooner(self.wake, end(period.start, self.every)));
        false
    }

    /// The counts of the periods that ended by `now`, each given once, by callsite; all of them when `now` is `None`,
    /// at the writer's end.
    ///
    /// Nothing is allocated when none is due. When `now` lies before a time seen earlier, the clock stepped back: a
    /// period that began after `now` begins at `now` instead, so its count comes due one period later at most.
    pub(crate) fn due(&mut self, now: Option<Nanos<u64>>) -> Vec<Folded> {
        if let Some(now) = now {
            let stepped_back = now < self.last;
            self.last = now;
            if !stepped_back && self.wake.is_none_or(|wake| now < wake) {
                return Vec::new();
            }
        }
        let mut given = Vec::new();
        let mut wake = None;
        for place in &mut self.periods {
            let Some(period) = place else {
                continue;
            };
            if let Some(now) = now {
                period.start = period.start.min(now);
            }
            let over = now.is_none_or(|now| period.over(now, self.every));
            let lines = if over { period.counted() } else { period.owed };
            if lines.get() > 0 {
                given.push(Folded {
                    callsite: period.callsite,
                    lines,
                });
            }
            if over {
                *place = None;
                continue;
            }
            period.owed = Count::new(0);
            if period.held.get() > 0 {
                wake = Some(sooner(wake, end(period.start, self.every)));
            }
        }
        self.wake = wake;
        given
    }
}

/// The end of a period of `every` begun at `start`.
const fn end(start: Nanos<u64>, every: Nanos<u64>) -> Nanos<u64> {
    Nanos::new(start.get().saturating_add(every.get()))
}

/// The earlier of `wake`, when there is one, and `end`.
fn sooner(wake: Option<Nanos<u64>>, end: Nanos<u64>) -> Nanos<u64> {
    wake.map_or(end, |wake| wake.min(end))
}

#[cfg(test)]
mod tests {
    use logweaver_marks::CALLSITES_MAX;

    use super::*;

    const DISK: u32 = 1;
    const LINK: u32 = 2;

    fn id(n: u32) -> CallsiteId {
        CallsiteId::new(n).unwrap()
    }

    fn at(secs: u64) -> Nanos<u64> {
        Nanos::new(secs.checked_mul(1_000_000_000).unwrap())
    }

    /// Two lines of a callsite, then a count each 60 s.
    fn folding() -> Folding {
        Folding::new(Repeats {
            first: Count::new(2),
            every: Secs::new(60),
        })
    }

    /// How many of `lines` lines of `callsite` at `secs` are written.
    fn written(folding: &mut Folding, callsite: u32, secs: u64, lines: u32) -> usize {
        (0..lines).filter(|_| folding.writes(id(callsite), at(secs))).count()
    }

    /// The counts due at `secs`, as (callsite, lines).
    fn due(folding: &mut Folding, secs: Option<u64>) -> Vec<(u32, u64)> {
        let counts = folding.due(secs.map(at));
        counts.iter().map(|f| (f.callsite.get(), f.lines.get())).collect()
    }

    #[test]
    fn no_line_seen_gives_no_count() {
        let mut folding = folding();
        assert_eq!(due(&mut folding, Some(0)), []);
        assert_eq!(due(&mut folding, Some(1000)), []);
        assert_eq!(due(&mut folding, None), []);
    }

    #[test]
    fn as_many_lines_as_the_first_give_no_count() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 2), 2);
        assert_eq!(due(&mut folding, Some(60)), []);
        assert_eq!(due(&mut folding, None), []);
    }

    #[test]
    fn a_count_comes_once_at_the_periods_end_with_no_new_line() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 10, 7), 2);
        assert_eq!(due(&mut folding, Some(69)), [], "the period runs from the first line");
        assert_eq!(due(&mut folding, Some(70)), [(DISK, 5)]);
        assert_eq!(due(&mut folding, Some(70)), [], "given once");
        assert_eq!(due(&mut folding, None), [], "and not again at the end");
    }

    #[test]
    fn the_next_period_writes_its_first_lines_again() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 3), 2);
        assert_eq!(due(&mut folding, Some(60)), [(DISK, 1)]);
        assert_eq!(written(&mut folding, DISK, 200, 3), 2);
        assert_eq!(due(&mut folding, Some(259)), []);
        assert_eq!(due(&mut folding, Some(260)), [(DISK, 1)]);
    }

    #[test]
    fn callsites_are_counted_apart_and_given_in_their_order() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, LINK, 0, 5), 2);
        assert_eq!(written(&mut folding, DISK, 0, 4), 2);
        assert_eq!(
            due(&mut folding, Some(60)),
            [(DISK, 2), (LINK, 3)],
            "a tie of their ends"
        );
    }

    #[test]
    fn a_count_due_leaves_the_periods_still_running() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 3), 2);
        assert_eq!(written(&mut folding, LINK, 30, 3), 2);
        assert_eq!(due(&mut folding, Some(60)), [(DISK, 1)]);
        assert_eq!(written(&mut folding, LINK, 61, 1), 0, "still counted");
        assert_eq!(due(&mut folding, Some(89)), []);
        assert_eq!(due(&mut folding, Some(90)), [(LINK, 2)]);
    }

    #[test]
    fn a_period_that_ends_between_two_drains_keeps_its_count() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 5), 2);
        assert_eq!(
            written(&mut folding, DISK, 60, 4),
            2,
            "a new period before its count was given"
        );
        assert_eq!(due(&mut folding, Some(61)), [(DISK, 3)], "the ended period's");
        assert_eq!(due(&mut folding, Some(119)), []);
        assert_eq!(due(&mut folding, Some(120)), [(DISK, 2)]);
    }

    #[test]
    fn periods_ended_between_two_drains_are_summed() {
        let mut folding = folding();
        for secs in [0, 60, 120] {
            assert_eq!(written(&mut folding, DISK, secs, 3), 2);
        }
        assert_eq!(due(&mut folding, Some(180)), [(DISK, 3)]);
        assert_eq!(due(&mut folding, None), []);
    }

    #[test]
    fn the_end_gives_the_counts_of_periods_still_running() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 3), 2);
        assert_eq!(written(&mut folding, LINK, 5, 4), 2);
        assert_eq!(due(&mut folding, None), [(DISK, 1), (LINK, 2)]);
        assert_eq!(due(&mut folding, None), []);
    }

    #[test]
    fn a_line_of_before_the_periods_start_is_in_it() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 100, 2), 2);
        assert_eq!(written(&mut folding, DISK, 99, 1), 0, "another thread's, drained later");
        assert_eq!(due(&mut folding, Some(160)), [(DISK, 1)]);
    }

    #[test]
    fn a_clock_that_steps_back_holds_a_count_one_period_at_most() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 1000, 5), 2);
        assert_eq!(due(&mut folding, Some(10)), [], "begins again at 10 s");
        assert_eq!(written(&mut folding, DISK, 20, 1), 0);
        assert_eq!(due(&mut folding, Some(69)), []);
        assert_eq!(due(&mut folding, Some(70)), [(DISK, 4)]);
        assert_eq!(due(&mut folding, None), []);
    }

    #[test]
    fn a_first_of_none_only_counts() {
        let mut folding = Folding::new(Repeats {
            first: Count::new(0),
            every: Secs::new(60),
        });
        assert_eq!(written(&mut folding, DISK, 0, 3), 0);
        assert_eq!(due(&mut folding, Some(60)), [(DISK, 3)]);
    }

    #[test]
    fn a_period_of_no_length_writes_every_line() {
        let mut folding = Folding::new(Repeats {
            first: Count::new(1),
            every: Secs::new(0),
        });
        assert_eq!(written(&mut folding, DISK, 5, 4), 4);
        assert_eq!(due(&mut folding, Some(5)), []);
    }

    #[test]
    fn the_longest_period_at_the_clocks_end_loses_no_count() {
        let mut folding = Folding::new(Repeats {
            first: Count::new(1),
            every: Secs::new(u32::MAX),
        });
        let last = Nanos::new(u64::MAX);
        assert!(folding.writes(id(DISK), last));
        assert!(!folding.writes(id(DISK), last));
        assert_eq!(folding.due(Some(last)), [], "its end lies past the clock's");
        assert_eq!(due(&mut folding, None), [(DISK, 1)]);
    }

    #[test]
    fn a_callsite_past_the_most_a_program_has_is_written_and_not_kept() {
        let mut folding = folding();
        let past = u32::try_from(CALLSITES_MAX).unwrap() + 1;
        assert_eq!(written(&mut folding, past, 0, 5), 5);
        assert!(folding.periods.is_empty());
    }

    #[test]
    fn nothing_due_allocates_nothing() {
        let mut folding = folding();
        assert_eq!(written(&mut folding, DISK, 0, 3), 2);
        assert_eq!(folding.due(Some(at(1))).capacity(), 0);
    }
}
