//! The projects of a unit whose runs are short: past so many runs a start goes on in the next project (CAP-36).
//!
//! A project's runs are read at its open, so its cost grows with them. A project that holds [`UNIT_RUNS_MAX`] runs is
//! full: the next start begins `log+1`, then `log+2` and on. `+N` numbers the projects of one process after another,
//! `_N` those of processes that ran at once ([`super::instance`]); `log_1+2` is the third of the second process.
//!
//! The runs are counted while the project's lock is held, so no project takes more than its share, whatever other
//! starts do meanwhile.
//!
//! A project of another file format is left to the build that writes it (CAP-37). Two builds that take turns each go on
//! in their own newest project.

use std::error::Error;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use eventfull_core::RunRecordOwned;
use eventfull_store::{ProjectFile, ProjectOptions, RunFile, RunOptions, StoreError};

use super::instance::held;
use super::passed::{PassedOver, caused, lies_in_the_project, other_format};

/// The runs a unit's project takes before the next is begun, unless [`Setup::runs_max`](crate::Setup::runs_max) says
/// otherwise.
///
/// It keeps a run of one line under 10 ms at the median on a busy PC (BENCH-5): 24 runs took 13 to 18 ms there, and 32
/// took 8.5 ms on a quiet one. Each earlier run of the project costs a start up to 0.6 ms. A new project costs about
/// 147 KB, which its runs share.
pub const UNIT_RUNS_MAX: NonZeroU32 = NonZeroU32::MIN.saturating_add(15);

/// Projects of one name a start tries at most: the newest and those of other formats before it, and as many new ones
/// that other starts fill or damage takes meanwhile.
const TRIES_MAX: usize = 16;

/// Parts a project's name from its number among those begun one after another.
const ROLL: char = '+';

/// A run begun in a project.
pub(super) struct Begun {
    pub(super) run: RunFile,
    /// Whether this start created the project.
    pub(super) created: bool,
    /// How the run before it ended; `None` when the start found none.
    pub(super) before: Option<RunBefore>,
}

/// How the run before this one ended, in the project the start went on in or found full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunBefore {
    /// Its logging was ended, by [`Logging::finish`](crate::Logging::finish) or the guard's drop.
    Closed,
    /// Its process stopped before that: it was killed, crashed, or the machine went down.
    Cut,
}

/// How the newest run of `project` ended.
fn newest_end(project: &ProjectFile) -> Option<RunBefore> {
    let state = project.state();
    let newest = state.runs.values().max_by_key(|run| run.opened)?;
    Some(if newest.closes > 0 && !newest.recovered && !newest.aborted {
        RunBefore::Closed
    } else {
        RunBefore::Cut
    })
}

/// What a start finds at one project's path.
pub(super) enum Look {
    /// Room for a run, which is begun.
    Begun(Begun),
    /// Another process writes it.
    Held,
    /// It takes no more runs, or it was removed meanwhile.
    Full(Option<RunBefore>),
    /// It is left as it is.
    Passed(PassedOver),
}

/// The run a start begins.
pub(super) struct Wanted<'a> {
    pub(super) record: &'a RunRecordOwned,
    pub(super) project: &'a ProjectOptions,
    pub(super) run: &'a RunOptions,
    /// The runs a project takes; `None` for no limit.
    pub(super) runs_max: Option<NonZeroU32>,
}

/// Begins `wanted` in the newest of `names`' projects of the name `first` while it takes runs, else in a new one after
/// it. `None` when another process holds it. The projects left for what they hold are added to `passed`.
///
/// `names` are the folders there when the start began.
pub(super) fn begin(
    first: &Path,
    names: &[OsString],
    wanted: &Wanted<'_>,
    passed: &mut Vec<PassedOver>,
) -> Result<Option<Begun>, StoreError> {
    let mut rolls: Vec<u32> = names.iter().filter_map(|name| roll_of(name, first)).collect();
    rolls.sort_unstable_by(|a, b| b.cmp(a));
    let mut before = None;
    for roll in rolls.iter().take(TRIES_MAX) {
        match go_on(&rolled(first, *roll), wanted)? {
            Look::Begun(begun) => return Ok(Some(begun)),
            Look::Held => return Ok(None),
            Look::Full(end) => {
                before = end;
                break;
            }
            Look::Passed(project) => {
                let look_before = project.is_of_format();
                passed.push(project);
                if !look_before {
                    break;
                }
            }
        }
    }
    let next = rolls.first().map_or(0, |newest| newest.saturating_add(1));
    for roll in (next..=u32::MAX).take(TRIES_MAX) {
        match look(&rolled(first, roll), wanted)? {
            Look::Begun(begun) => {
                return Ok(Some(Begun {
                    before: begun.before.or(before),
                    ..begun
                }));
            }
            Look::Held => return Ok(None),
            Look::Full(end) => before = end.or(before),
            Look::Passed(project) => passed.push(project),
        }
    }
    Ok(None)
}

/// The names in the folder of the project at `first`; none when it is not there.
pub(super) fn names(first: &Path) -> Result<Vec<OsString>, StoreError> {
    let folder = first
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let failed = |error| StoreError::Io {
        what: "list the unit's projects",
        path: folder.to_owned(),
        error,
    };
    match std::fs::read_dir(folder) {
        Ok(entries) => entries.map(|entry| Ok(entry.map_err(failed)?.file_name())).collect(),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(failed(e)),
    }
}

/// The path of project `roll` of those named as `first`: `first` itself for 0.
fn rolled(first: &Path, roll: u32) -> PathBuf {
    if roll == 0 {
        return first.to_owned();
    }
    let mut name = first.file_name().map(OsString::from).unwrap_or_default();
    name.push(format!("{ROLL}{roll}"));
    first.with_file_name(name)
}

/// Which project of those named as `first` the folder `name` is; `None` for another's.
fn roll_of(name: &OsString, first: &Path) -> Option<u32> {
    let rest = name.to_str()?.strip_prefix(first.file_name()?.to_str()?)?;
    if rest.is_empty() {
        return Some(0);
    }
    let digits = rest.strip_prefix(ROLL)?;
    let roll: u32 = digits.parse().ok()?;
    // one name per number: no `+01`
    (roll > 0 && roll.to_string() == digits).then_some(roll)
}

/// Begins `wanted` in the project at `path`, created when there is none.
pub(super) fn look(path: &Path, wanted: &Wanted<'_>) -> Result<Look, StoreError> {
    let there = path.try_exists().map_err(|error| StoreError::Io {
        what: "look for a project",
        path: path.to_owned(),
        error,
    })?;
    if !there {
        match ProjectFile::create(path, wanted.project.clone()) {
            Ok(project) => {
                let run = RunFile::begin(project, wanted.record, wanted.run.clone())?;
                return Ok(Look::Begun(Begun {
                    run,
                    created: true,
                    before: None,
                }));
            }
            Err(e) if held(&e) => return Ok(Look::Held),
            // another start made it since
            Err(e) if caused(&e, |e| is_io(e, ErrorKind::AlreadyExists)) => {}
            Err(e) => return Err(e),
        }
    }
    go_on(path, wanted)
}

/// Begins `wanted` in the project there is at `path`.
fn go_on(path: &Path, wanted: &Wanted<'_>) -> Result<Look, StoreError> {
    if let Some(passed) = other_format(path) {
        return Ok(Look::Passed(passed));
    }
    match open(path, wanted) {
        Ok((Some(run), before)) => Ok(Look::Begun(Begun {
            run,
            created: false,
            before,
        })),
        Ok((None, before)) => Ok(Look::Full(before)),
        Err(e) if held(&e) => Ok(Look::Held),
        Err(e) if lies_in_the_project(&e) => Ok(Look::Passed(PassedOver::unreadable(path, e))),
        Err(e) => Err(e),
    }
}

/// Opens the project at `path` and begins `wanted` in it, no run when it is full or gone; and how its newest run before
/// ended.
fn open(path: &Path, wanted: &Wanted<'_>) -> Result<(Option<RunFile>, Option<RunBefore>), StoreError> {
    let project = ProjectFile::open(path, wanted.project.clone())?;
    let before = newest_end(&project);
    let runs = u32::try_from(project.runs_len()).unwrap_or(u32::MAX);
    let full = wanted.runs_max.is_some_and(|max| runs >= max.get());
    // Another process's trim removes its files while a start waits for their lock
    if full || !path.try_exists().unwrap_or(true) {
        project.close()?;
        return Ok((None, before));
    }
    let run = RunFile::begin(project, wanted.record, wanted.run.clone())?;
    Ok((Some(run), before))
}

/// Whether `error` is the system's error `kind`.
fn is_io(error: &(dyn Error + 'static), kind: ErrorKind) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projects_number_is_read_from_its_name_alone() {
        let roll = |name: &str| roll_of(&OsString::from(name), Path::new("logs/log"));
        assert_eq!(roll("log"), Some(0));
        assert_eq!(roll("log+12"), Some(12));
        for other in [
            "log_1",
            "log_1+2",
            "log-east+1",
            "log+0",
            "log+01",
            "log+",
            "log+x",
            "lo",
            "logs",
        ] {
            assert_eq!(roll(other), None, "{other}");
        }
        assert_eq!(rolled(Path::new("logs/log_1"), 2), PathBuf::from("logs/log_1+2"));
        assert_eq!(rolled(Path::new("logs/log"), 0), PathBuf::from("logs/log"));
    }
}
