//! Overviews of runs read together: where the time went, the spans that took long, the errors and warnings, and
//! what changed between two sets of runs.
//!
//! Each overview walks every lane of every run once. Marks are grouped by their callsite's name, so the runs of
//! several processes, or of two builds, add up; a mark whose callsite has no definition groups under no name. A
//! length is a mark's end less its start on its own host's clock, in nanoseconds: it needs no map between clocks.

use std::collections::BTreeMap;
use std::fmt;

use eventfull_core::TrackId;
use eventfull_store::{PieceSources, StoreError};
use exact_units::{Count, Nanos, units};

use crate::align::AlignError;
use crate::join::{JoinError, Runs};
use crate::scan;
use crate::sites::Sites;

mod diff;
mod long;
mod problems;

pub use self::diff::SiteChange;
pub use self::long::{Long, Over, SPANS_OVER_MAX};
pub use self::problems::Problem;

/// The marks of one callsite and their time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteTime {
    /// The callsite's name; `None` for marks whose callsite has no definition.
    pub name: Option<String>,
    /// Its marks: spans and instants.
    pub count: Count<units::Item, u64>,
    /// The lengths of its spans summed: a span nested in another of the callsite counts in both.
    pub total: Nanos<u64>,
    /// The length of its longest span.
    pub max: Nanos<u64>,
}

/// The marks of one thread of one run and the time it spent in spans.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadTime {
    /// Its run: the index of its chain among those [`Runs::new`] took.
    pub run: usize,
    /// Its name, as the run's lanes give it: threads of one name that ran one after the other are one, and so are those
    /// without a name ([`SHARED`](logweaver::tracks::SHARED)).
    pub thread: String,
    /// Its marks at every depth.
    pub count: Count<units::Item, u64>,
    /// The lengths of its outermost spans summed: the time it spent in any span.
    pub busy: Nanos<u64>,
}

/// Where the time of runs went: per callsite and per thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    /// Each callsite with marks, the one with the most time first, then by name.
    pub sites: Vec<SiteTime>,
    /// Each thread with marks, by run and name. The async spans, which belong to no thread, are left out: their
    /// time is in [`Self::sites`].
    pub threads: Vec<ThreadTime>,
}

impl Profile {
    /// The time of every mark of `runs`, per callsite and per thread.
    ///
    /// # Errors
    ///
    /// When a lane, a mark or a callsite track could not be read.
    pub fn read<P: PieceSources + Sync>(runs: &Runs<P>) -> Result<Self, OverviewError> {
        let sites = runs
            .runs
            .iter()
            .map(|r| Sites::read(&r.chain))
            .collect::<Result<Vec<_>, _>>()?;
        let mut by_name: BTreeMap<Option<String>, SiteTime> = BTreeMap::new();
        let mut by_thread: BTreeMap<(usize, String), ThreadTime> = BTreeMap::new();
        let mut threads: BTreeMap<(usize, TrackId), String> = BTreeMap::new();
        scan::each_mark(runs, |seen| {
            let name = sites.get(seen.run).and_then(|s| s.get(seen.item.callsite));
            let name = name.map(|d| d.name.clone());
            let length = seen.length();
            let site = by_name.entry(name.clone()).or_insert_with(|| SiteTime {
                name,
                count: Count::new(0),
                total: Nanos::new(0),
                max: Nanos::new(0),
            });
            site.count = Count::new(site.count.get().saturating_add(1));
            site.total = Nanos::new(site.total.get().saturating_add(length));
            site.max = Nanos::new(site.max.get().max(length));
            if !seen.lane.asynchronous {
                let thread = threads.entry((seen.run, seen.lane.track)).or_insert_with(|| {
                    let run = runs.runs.get(seen.run);
                    run.map(|r| scan::thread_name(r, seen.lane)).unwrap_or_default()
                });
                let time = by_thread
                    .entry((seen.run, thread.clone()))
                    .or_insert_with(|| ThreadTime {
                        run: seen.run,
                        thread: thread.clone(),
                        count: Count::new(0),
                        busy: Nanos::new(0),
                    });
                time.count = Count::new(time.count.get().saturating_add(1));
                if seen.lane.depth == 0 {
                    time.busy = Nanos::new(time.busy.get().saturating_add(length));
                }
            }
            Ok::<_, OverviewError>(())
        })?;
        let mut sites: Vec<SiteTime> = by_name.into_values().collect();
        sites.sort_by_key(|s| std::cmp::Reverse(s.total.get()));
        Ok(Self {
            sites,
            threads: by_thread.into_values().collect(),
        })
    }

    /// The time of callsite `name`.
    #[must_use]
    pub fn site(&self, name: &str) -> Option<&SiteTime> {
        self.sites.iter().find(|s| s.name.as_deref() == Some(name))
    }
}

/// Why an overview could not be read.
#[derive(Debug)]
pub enum OverviewError {
    /// A run, a lane or a mark could not be read.
    Join(JoinError),
    /// A time could not be put on the clock asked for.
    Align(AlignError),
}

impl fmt::Display for OverviewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Join(e) => write!(f, "the runs could not be read: {e}"),
            Self::Align(e) => write!(f, "a time could not be aligned: {e}"),
        }
    }
}

impl std::error::Error for OverviewError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Join(e) => Some(e),
            Self::Align(e) => Some(e),
        }
    }
}

impl From<JoinError> for OverviewError {
    fn from(e: JoinError) -> Self {
        Self::Join(e)
    }
}

impl From<StoreError> for OverviewError {
    fn from(e: StoreError) -> Self {
        Self::Join(JoinError::Store(e))
    }
}

impl From<shrink_wrap::Error> for OverviewError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Join(JoinError::Decode(e))
    }
}

impl From<AlignError> for OverviewError {
    fn from(e: AlignError) -> Self {
        Self::Align(e)
    }
}
