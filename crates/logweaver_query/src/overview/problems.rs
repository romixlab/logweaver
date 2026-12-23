//! The errors and warnings of runs, grouped.

use std::collections::BTreeMap;

use eventfull_store::PieceSources;
use eventfull_time::{At, ClockKey, Mapped};
use exact_units::{Count, units};
use logweaver_core::Level;
use logweaver_redact::Policy;

use super::OverviewError;
use crate::align::Clocks;
use crate::join::Runs;
use crate::scan;
use crate::sites::{self, Sites};

/// The errors or warnings of one callsite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Their level: [`Level::Error`] or [`Level::Warn`].
    pub level: Level,
    /// Their callsite's name.
    pub name: String,
    /// How many there are.
    pub count: Count<units::Item, u64>,
    /// The start of the first, on the clock asked for, with its error bound in its ticks.
    pub first: Mapped,
    /// The start of the last, on the clock asked for.
    pub last: Mapped,
    /// The message of the first, put together with its arguments as the policy asked for lets them through.
    pub message: String,
}

impl Problem {
    /// The errors and warnings of `runs`, grouped by level and callsite: errors first, then the most frequent.
    ///
    /// Times are put on clock `to`: `logweaver::clock::UTC_CLOCK` dates them, a host's clock places them among
    /// that host's marks. A mark whose callsite has no definition has no level and is left out.
    ///
    /// `policy` replaces the private values in the messages; a secret one is hidden under every policy.
    ///
    /// # Errors
    ///
    /// When a lane, a mark or a map track could not be read, or the start of an error or a warning could not be put
    /// on `to`.
    pub fn read<P: PieceSources + Sync>(
        runs: &Runs<P>,
        to: ClockKey,
        policy: &Policy,
    ) -> Result<Vec<Self>, OverviewError> {
        let sites = runs
            .runs
            .iter()
            .map(|r| Sites::read(&r.chain))
            .collect::<Result<Vec<_>, _>>()?;
        let lanes = runs.runs.iter().flat_map(|r| r.lanes.iter().map(|l| l.clock));
        let clocks = Clocks::of_chains(runs.chains(), lanes, to)?;
        let mut groups: BTreeMap<(Level, String), Self> = BTreeMap::new();
        scan::each_mark(runs, |seen| {
            let Some(def) = sites.get(seen.run).and_then(|s| s.get(seen.item.callsite)) else {
                return Ok(());
            };
            if def.level > Level::Warn {
                return Ok(());
            }
            let at = clocks.align(At::new(seen.lane.clock, seen.start))?;
            let key = (def.level, def.name.clone());
            let problem = groups.entry(key).or_insert_with(|| Self {
                level: def.level,
                name: def.name.clone(),
                count: Count::new(0),
                first: at,
                last: at,
                message: sites::redact(def, &seen.item.args, policy).message,
            });
            problem.count = Count::new(problem.count.get().saturating_add(1));
            if at.at.tick < problem.first.at.tick {
                problem.first = at;
                problem.message = sites::redact(def, &seen.item.args, policy).message;
            }
            if at.at.tick > problem.last.at.tick {
                problem.last = at;
            }
            Ok::<_, OverviewError>(())
        })?;
        let mut problems: Vec<Self> = groups.into_values().collect();
        problems.sort_by_key(|p| (p.level, std::cmp::Reverse(p.count.get())));
        Ok(problems)
    }
}
