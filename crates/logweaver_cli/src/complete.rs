//! Live values for the shell's completion.

use std::collections::BTreeMap;
use std::path::PathBuf;

use clap_complete::engine::CompletionCandidate;
use jiff::{Timestamp, ZonedDateTime};
use logweaver::places::{Env, check_unit};
use logweaver_answer::{About, Utc, Window};
use logweaver_query::filter::Filter;
use logweaver_query::find::{find, projects};

/// How far back the last run of a unit is looked for: a week. A completion waits for it, so it reads few files.
const RECENT: i64 = 7 * 86_400 * 1_000_000_000;

/// The units with a log under the standard places, each with the time of its last run. It never fails: a folder that
/// cannot be read gives none.
pub(crate) fn units() -> Vec<CompletionCandidate> {
    units_in(&Env::from_process().roots(), &ZonedDateTime::now())
        .into_iter()
        .map(|(unit, last)| CompletionCandidate::new(unit).help(Some(last.into())))
        .collect()
}

/// The units with a log under `roots`, by name, and what is known of the last run of each at `now`.
fn units_in(roots: &[PathBuf], now: &ZonedDateTime) -> BTreeMap<String, String> {
    let named = roots.iter().filter_map(|root| projects(root).ok()).flatten();
    let mut started: BTreeMap<String, Option<Utc>> = named
        .filter(|(unit, _)| check_unit(unit).is_ok())
        .map(|(unit, _)| (unit, None))
        .collect();
    if started.is_empty() {
        return BTreeMap::new();
    }
    let end = i64::try_from(now.timestamp().as_nanosecond()).unwrap_or(i64::MAX);
    let recent = Window {
        from: Utc(end.saturating_sub(RECENT)),
        to: Utc(end),
    };
    // The PC's name stands in gaps only, and those are left out here
    let found = find(roots, "", recent, &Filter::new(&About::default()));
    for log in found.logs {
        let last = log.runs.iter().map(|run| run.started).max();
        if let Some(known) = started.get_mut(&log.unit) {
            *known = (*known).max(last);
        }
    }
    let help = |at: Option<Utc>| match at.and_then(|at| Timestamp::from_nanosecond(i128::from(at.0)).ok()) {
        Some(at) => {
            let at = at.to_zoned_datetime(now.time_zone().clone());
            format!("last run started {}", at.strftime("%-d %b %Y %H:%M"))
        }
        None => "no run in the last 7 days".to_owned(),
    };
    started.into_iter().map(|(unit, at)| (unit, help(at))).collect()
}

#[cfg(test)]
mod tests {
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    use super::*;

    fn now() -> ZonedDateTime {
        date(2026, 12, 12)
            .at(20, 0, 0, 0)
            .to_zoned_datetime(TimeZone::UTC)
            .unwrap()
    }

    #[test]
    fn a_root_that_is_missing_or_empty_gives_no_unit() {
        let root = tempfile::tempdir().unwrap();
        let roots = [root.path().join("missing"), root.path().to_owned()];
        assert!(units_in(&roots, &now()).is_empty());
        assert!(units_in(&[], &now()).is_empty());
    }

    #[test]
    fn a_unit_whose_log_cannot_be_read_is_still_named() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("backupd").join("log")).unwrap();
        let units = units_in(&[root.path().to_owned(), root.path().to_owned()], &now());
        assert_eq!(
            units.into_iter().collect::<Vec<_>>(),
            [("backupd".to_owned(), "no run in the last 7 days".to_owned())]
        );
    }
}
