//! Repeats of an echoed line: the first few are written, the rest are counted.

use exact_units::{Count, Nanos, Secs, units};
use logweaver_marks::CallsiteId;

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

/// The callsites in a period and their counts, on the host clock the records carry.
#[derive(Debug)]
pub(crate) struct Folding {
    rule: Repeats,
}

impl Folding {
    /// No callsite seen yet.
    pub(crate) fn new(rule: Repeats) -> Self {
        Self { rule }
    }

    /// Whether the line of `callsite` at `at` is written; one that is not is counted.
    pub(crate) fn writes(&mut self, callsite: CallsiteId, at: Nanos<u64>) -> bool {
        let _asked = (self.rule, callsite, at);
        todo!("CAP-32")
    }

    /// The counts of the periods that ended by `now`, each given once, by callsite; all of them when `now` is `None`,
    /// at the writer's end.
    pub(crate) fn due(&mut self, now: Option<Nanos<u64>>) -> Vec<Folded> {
        let _asked = (self.rule, now);
        todo!("CAP-32")
    }
}
