//! The spans of runs that took at least a given time.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use eventfull_core::TrackId;
use eventfull_store::PieceSources;
use exact_units::{Count, Nanos, units};

use super::OverviewError;
use crate::join::{JoinError, Mark, Runs};
use crate::scan::{self, Reader};
use crate::sites::Sites;

/// The longest spans [`Over::read`] gives at most; it counts the others.
pub const SPANS_OVER_MAX: Count<units::Item, u32> = Count::new(1 << 16);

/// A span that took long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Long {
    /// The span.
    pub mark: Mark,
    /// Its callsite's name; `None` when the callsite has no definition.
    pub name: Option<String>,
    /// Its thread's name, as the run's lanes give it.
    pub thread: String,
    /// Its length.
    pub length: Nanos<u64>,
}

/// The spans of runs that took at least a given time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Over {
    /// The longest of them, up to [`SPANS_OVER_MAX`], the longest first.
    pub spans: Vec<Long>,
    /// All of them, those left out of [`Self::spans`] included.
    pub matched: Count<units::Item, u64>,
}

impl Over {
    /// The spans of `runs` whose length is `at_least` or more; instants take no time and are never among them.
    ///
    /// # Errors
    ///
    /// When a lane, a mark or a callsite track could not be read.
    pub fn read<P: PieceSources + Sync>(runs: &Runs<P>, at_least: Nanos<u64>) -> Result<Self, OverviewError> {
        let keep = usize::try_from(SPANS_OVER_MAX.get()).unwrap_or(usize::MAX);
        // the shortest kept on top, to be dropped for a longer one
        let mut kept: BinaryHeap<Reverse<(u64, usize, TrackId, u64)>> = BinaryHeap::new();
        let mut matched: u64 = 0;
        scan::each_mark(runs, |seen| {
            let length = seen.length();
            if seen.start == seen.end || length < at_least.get() {
                return Ok::<_, OverviewError>(());
            }
            matched = matched.saturating_add(1);
            kept.push(Reverse((length, seen.run, seen.lane.track, seen.ordinal)));
            if kept.len() > keep {
                kept.pop();
            }
            Ok(())
        })?;
        let sites = runs
            .runs
            .iter()
            .map(|r| Sites::read(&r.chain))
            .collect::<Result<Vec<_>, _>>()?;
        let mut reader = Reader::new(runs);
        let mut spans = Vec::with_capacity(kept.len());
        for Reverse((length, run, track, ordinal)) in kept.into_sorted_vec() {
            let gone = JoinError::Gone { track, ordinal };
            let lane = runs
                .runs
                .get(run)
                .and_then(|r| r.lanes.iter().find(|l| l.track == track));
            let lane = *lane.ok_or(gone)?;
            let mark = reader.read((run, lane, ordinal))?;
            let name = sites.get(run).and_then(|s| s.get(mark.item.callsite));
            spans.push(Long {
                name: name.map(|d| d.name.clone()),
                thread: runs
                    .runs
                    .get(run)
                    .map(|r| scan::thread_of(r, &lane, &mark))
                    .unwrap_or_default(),
                length: Nanos::new(length),
                mark,
            });
        }
        Ok(Self {
            spans,
            matched: Count::new(matched),
        })
    }
}
