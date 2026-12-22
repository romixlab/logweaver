//! The standard places of programs' logs, for the programs that write them and the tools that find them.
//!
//! | Program | Its folder |
//! |---|---|
//! | a system unit | `/var/log/logweaver/UNIT`, named in `$LOGS_DIRECTORY` as systemd does |
//! | any other | `$XDG_STATE_HOME/logweaver/UNIT`, or `~/.local/state/logweaver/UNIT` |
//!
//! The project in it is `log`; another process of the same unit takes `log_1` and on ([`crate::Setup::instance`]).

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

/// The folder of the system units' logs.
pub const SYSTEM_ROOT: &str = "/var/log/logweaver";

/// The folder in a user's state folder that holds their programs' logs.
pub const FOLDER: &str = "logweaver";

/// The project's name in a unit's folder.
pub const PROJECT: &str = "log";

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
        let _asked = (self, unit);
        todo!("CAP-31")
    }

    /// The folders that hold units' folders, for a reader: [`SYSTEM_ROOT`], then the user's own.
    pub fn roots(&self) -> Vec<PathBuf> {
        todo!("CAP-31")
    }
}

/// Checks that `unit` names a folder alone: ASCII letters, digits, `.`, `_`, `-` and `@`, no dot first, at most
/// [`UNIT_BYTES_MAX`] bytes.
///
/// # Errors
///
/// When it does not.
pub fn check_unit(unit: &str) -> Result<(), PlaceError> {
    let _asked = unit;
    todo!("CAP-31")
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
