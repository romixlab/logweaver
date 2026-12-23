//! The standard places of programs' logs, for the programs that write them and the tools that find them.
//!
//! | Program | Its folder |
//! |---|---|
//! | a system unit | `/var/log/logweaver/UNIT`, named in `$LOGS_DIRECTORY` as systemd does |
//! | a user unit with `LogsDirectory=` | `$XDG_STATE_HOME/log/logweaver/UNIT`, or `~/.local/state/log/logweaver/UNIT`, named in `$LOGS_DIRECTORY` too |
//! | any other | `$XDG_STATE_HOME/logweaver/UNIT`, or `~/.local/state/logweaver/UNIT` |
//!
//! The project in it is `log`. A name says why there is another:
//!
//! | Name | The project |
//! |---|---|
//! | `log_1`, `log_2` | of a process that ran while others wrote the ones before ([`crate::Setup::instances_max`]), or that left those ([`crate::PassedOver`]) |
//! | `log-ID` | of the instance `ID` ([`crate::Setup::instance`]) |
//! | `log+1`, `log_1+1`, `log-ID+1` | begun after the one before was full ([`crate::Setup::runs_max`]), or left for what it holds ([`crate::PassedOver`]) |
//!
//! So `log` and `log_1` may hold runs of one moment. `log+1` holds only runs later than those of `log`, unless builds of
//! different file formats take turns: each goes on in its own.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// The folder of the system units' logs.
pub const SYSTEM_ROOT: &str = "/var/log/logweaver";

/// The folder in a user's state folder that holds their programs' logs.
pub const FOLDER: &str = "logweaver";

/// The folder in a user's state folder that systemd makes the `LogsDirectory=` folders of user units in.
const USER_UNITS: &str = "log";

/// The project's name in a unit's folder.
pub const PROJECT: &str = "log";

/// Whether the folder `name` in a unit's folder is one of its projects.
pub fn is_project(name: &str) -> bool {
    name.strip_prefix(PROJECT)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['_', '-', '+']))
}

/// Bytes a unit's name holds at most.
pub const UNIT_BYTES_MAX: usize = 64;

/// What the environment says about the places: read from the process once, given by a test.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Env {
    /// `$LOGS_DIRECTORY`: folders systemd gives a unit, parted by colons.
    pub logs_directory: Option<OsString>,
    /// `$XDG_STATE_HOME`; a relative path is ignored, as the XDG base directory rules ask.
    pub state_home: Option<OsString>,
    /// `$HOME`.
    pub home: Option<OsString>,
}

impl Env {
    /// The process's environment.
    pub fn from_process() -> Self {
        Self {
            logs_directory: std::env::var_os("LOGS_DIRECTORY"),
            state_home: std::env::var_os("XDG_STATE_HOME"),
            home: std::env::var_os("HOME"),
        }
    }

    /// The project path of program `unit`: in the folder of `$LOGS_DIRECTORY` that ends in `logweaver/UNIT` when there
    /// is one, else in the user's state folder.
    ///
    /// # Errors
    ///
    /// When `unit` names no folder alone, or no place is known: no such `$LOGS_DIRECTORY` and no home.
    pub fn project(&self, unit: &str) -> Result<PathBuf, PlaceError> {
        check_unit(unit)?;
        let own = Path::new(FOLDER).join(unit);
        let given = self
            .logs_directory
            .iter()
            .flat_map(std::env::split_paths)
            .find(|folder| folder.is_absolute() && folder.ends_with(&own));
        let folder = match given {
            Some(folder) => folder,
            None => self.state().ok_or(PlaceError::NoPlace)?.join(own),
        };
        Ok(folder.join(PROJECT))
    }

    /// The folders that hold units' folders, for a reader: [`SYSTEM_ROOT`], then the user's own, then the one of user
    /// units with `LogsDirectory=`. Each is named once, whether it exists or not.
    pub fn roots(&self) -> Vec<PathBuf> {
        let system = PathBuf::from(SYSTEM_ROOT);
        let state = self.state();
        let user = state.iter().map(|state| state.join(FOLDER));
        let units = state.iter().map(|state| state.join(USER_UNITS).join(FOLDER));
        let own = user.chain(units).filter(|root| *root != system);
        std::iter::once(system.clone()).chain(own).collect()
    }

    /// The user's state folder; `None` when nothing says where.
    fn state(&self) -> Option<PathBuf> {
        absolute(self.state_home.as_ref()).or_else(|| Some(absolute(self.home.as_ref())?.join(".local").join("state")))
    }
}

/// `value` as a folder; `None` when it is empty or relative, so that no log lands beside where a program was started.
fn absolute(value: Option<&OsString>) -> Option<PathBuf> {
    value.map(PathBuf::from).filter(|path| path.is_absolute())
}

/// Checks that `unit` names a folder alone: ASCII letters, digits, `.`, `_`, `-` and `@`, no dot first, at most
/// [`UNIT_BYTES_MAX`] bytes.
///
/// # Errors
///
/// When it does not.
pub fn check_unit(unit: &str) -> Result<(), PlaceError> {
    let fits = !unit.is_empty() && unit.len() <= UNIT_BYTES_MAX && !unit.starts_with('.');
    let named = unit
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@'));
    if fits && named {
        Ok(())
    } else {
        Err(PlaceError::Unit(unit.to_owned()))
    }
}

/// Why a program has no standard place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// The unit's name does not name a folder alone.
    Unit(String),
    /// Neither `$LOGS_DIRECTORY` nor a home folder says where.
    NoPlace,
}

impl fmt::Display for PlaceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unit(unit) => write!(f, "the unit name `{unit}` does not name a folder alone"),
            Self::NoPlace => f.write_str("no folder for the log: LOGS_DIRECTORY, XDG_STATE_HOME and HOME give none"),
        }
    }
}

impl std::error::Error for PlaceError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The environment with these values of `LOGS_DIRECTORY`, `XDG_STATE_HOME` and `HOME`; an empty one is set and empty.
    fn env(logs: Option<&str>, state: Option<&str>, home: Option<&str>) -> Env {
        Env {
            logs_directory: logs.map(OsString::from),
            state_home: state.map(OsString::from),
            home: home.map(OsString::from),
        }
    }

    fn project(env: &Env, unit: &str) -> PathBuf {
        env.project(unit).unwrap()
    }

    #[test]
    fn a_name_of_a_folder_alone_is_taken() {
        let long = "a".repeat(UNIT_BYTES_MAX);
        for good in ["backupd", "backup@home", "mail-server_2.v1", "7", "-", long.as_str()] {
            assert_eq!(check_unit(good), Ok(()), "{good:?}");
        }
    }

    #[test]
    fn a_name_of_no_folder_alone_is_refused() {
        let long = "a".repeat(UNIT_BYTES_MAX + 1);
        let bad = [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "/backupd",
            "../mailer",
            "a\\b",
            "a\0b",
            "a b",
            "a:b",
            "a\n",
            "\u{e4}",
            long.as_str(),
        ];
        let known = env(Some("/var/log/logweaver/backupd"), Some("/state"), Some("/home/u"));
        for unit in bad {
            let refused = PlaceError::Unit(unit.to_owned());
            assert_eq!(check_unit(unit), Err(refused.clone()), "{unit:?}");
            assert_eq!(known.project(unit), Err(refused), "{unit:?} with every place known");
        }
    }

    #[test]
    fn a_system_unit_writes_into_the_folder_systemd_gives() {
        let env = env(Some("/var/log/logweaver/backupd"), Some("/state"), Some("/home/u"));
        assert_eq!(project(&env, "backupd"), Path::new("/var/log/logweaver/backupd/log"));
    }

    #[test]
    fn of_several_folders_the_units_own_is_taken() {
        let logs = "/var/log/backupd:/var/log/logweaver/backupd-old:/var/log/logweaver/backupd/:/srv/logweaver/backupd";
        let env = env(Some(logs), None, None);
        assert_eq!(project(&env, "backupd"), Path::new("/var/log/logweaver/backupd/log"));
    }

    #[test]
    fn folders_that_are_not_the_units_leave_the_users_state_folder() {
        let others = [
            "",
            ":",
            "/var/log/backupd",
            "/var/log/logweaver",
            "/var/log/logweaver/mailer",
            "/var/log/logweaver/backupd/more",
            "/var/log/my-logweaver/backupd",
            "logweaver/backupd",
        ];
        for logs in others {
            let env = env(Some(logs), Some("/state"), None);
            assert_eq!(
                project(&env, "backupd"),
                Path::new("/state/logweaver/backupd/log"),
                "{logs:?}"
            );
        }
    }

    #[test]
    fn a_state_folder_not_set_empty_or_relative_leaves_the_home_folder() {
        for state in [None, Some(""), Some("state"), Some("./state")] {
            let env = env(None, state, Some("/home/u"));
            assert_eq!(
                project(&env, "backup@home"),
                Path::new("/home/u/.local/state/logweaver/backup@home/log"),
                "{state:?}"
            );
        }
    }

    #[test]
    fn no_absolute_folder_is_no_place() {
        for home in [None, Some(""), Some("u")] {
            let env = env(Some("/var/log/other"), Some("state"), home);
            assert_eq!(env.project("backupd"), Err(PlaceError::NoPlace), "{home:?}");
            assert_eq!(env.roots(), [PathBuf::from(SYSTEM_ROOT)], "{home:?}");
        }
    }

    #[test]
    fn the_roots_are_the_system_units_and_the_users_two() {
        let of = |state: Option<&str>| env(None, state, Some("/home/u")).roots();
        assert_eq!(
            of(Some("/state")),
            [SYSTEM_ROOT, "/state/logweaver", "/state/log/logweaver"].map(PathBuf::from)
        );
        assert_eq!(
            of(None),
            [
                SYSTEM_ROOT,
                "/home/u/.local/state/logweaver",
                "/home/u/.local/state/log/logweaver"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn a_users_root_that_is_the_system_units_is_named_once() {
        let of = |state: &str| env(None, Some(state), None).roots();
        assert_eq!(
            of("/var/log"),
            [SYSTEM_ROOT, "/var/log/log/logweaver"].map(PathBuf::from)
        );
        assert_eq!(of("/var"), [SYSTEM_ROOT, "/var/logweaver"].map(PathBuf::from));
    }

    #[test]
    fn a_users_project_lies_in_a_root_a_reader_looks_in() {
        let given = "/home/u/.local/state/log/logweaver/mailer";
        for logs in [None, Some(given)] {
            let env = env(logs, None, Some("/home/u"));
            let project = project(&env, "mailer");
            assert!(
                env.roots()
                    .iter()
                    .any(|root| root.join("mailer").join(PROJECT) == project),
                "{project:?}"
            );
        }
    }
}
