//! What can go wrong at the start and at the end of a setup's logging.

use std::fmt;
use std::num::NonZeroU16;

use eventfull_store::StoreError;
use exact_units::{Count, units};
use logweaver_marks::FilterError;

use super::PassedOver;
use crate::WriteError;

/// Why [`crate::Setup::start`] started nothing.
#[derive(Debug)]
pub enum StartError {
    /// Another [`crate::Logging`] guard lives: the marks are the process's, so one writes them at a time.
    Running,
    /// The filter's directives, from `LOGWEAVER_LOG`, were refused.
    Filter(FilterError),
    /// The producer's version is not semantic-version text.
    Version(String),
    /// The instance id names no file alone ([`crate::Setup::instance`]).
    Instance(String),
    /// Other processes hold every project the start tried ([`crate::Setup::instances_max`]).
    Held {
        /// The projects tried.
        tried: NonZeroU16,
    },
    /// Every project the start tried is held by another process or cannot be gone on in ([`PassedOver`]).
    NoneOpened {
        /// Those other processes hold.
        held: u16,
        /// Those passed over for what they hold, in the order tried.
        passed: Vec<PassedOver>,
    },
    /// The project could not be opened or created, or the run not begun in it.
    Store(StoreError),
    /// The writer could not begin its run or its sampler.
    Write(WriteError),
    /// The drain thread could not be started.
    Drain(std::io::Error),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running => f.write_str("logweaver is logging already: one guard at a time"),
            Self::Filter(_) => f.write_str("the filter was refused"),
            Self::Version(text) => write!(f, "the producer's version `{text}` is not a semantic version"),
            Self::Instance(id) => write!(f, "the instance id `{id}` does not name a file alone"),
            Self::Held { tried } => write!(f, "other processes hold all {tried} projects tried"),
            Self::NoneOpened { held, passed } => write!(
                f,
                "no log project could be opened: other processes hold {held}, and {} were passed over",
                passed.len()
            ),
            Self::Store(_) => f.write_str("the run's project could not be opened"),
            Self::Write(_) => f.write_str("the writer could not begin"),
            Self::Drain(_) => f.write_str("the drain thread could not be started"),
        }
    }
}

impl std::error::Error for StartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Filter(e) => Some(e),
            Self::Store(e) => Some(e),
            Self::NoneOpened { passed, .. } => passed
                .first()
                .map(|first| -> &(dyn std::error::Error + 'static) { first }),
            Self::Write(e) => Some(e),
            Self::Drain(e) => Some(e),
            Self::Running | Self::Version(_) | Self::Instance(_) | Self::Held { .. } => None,
        }
    }
}

impl From<FilterError> for StartError {
    fn from(e: FilterError) -> Self {
        Self::Filter(e)
    }
}

impl From<StoreError> for StartError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<WriteError> for StartError {
    fn from(e: WriteError) -> Self {
        Self::Write(e)
    }
}

/// What went wrong in a run that [`crate::Logging`] ended: the first error met.
#[derive(Debug)]
pub enum FinishError {
    /// The drain thread panicked, with this message. The run was not closed: the project's next open recovers it.
    Drain(String),
    /// Writing failed while the run was written: the first error, and the records lost since. The run was still
    /// finished and closed, with what was written before and after.
    Write {
        /// The first error met.
        first: WriteError,
        /// Records the writer took but could not write.
        lost: Count<units::Record, u64>,
    },
    /// The writer's last losses or its last seal failed. The run was not closed: the project's next open recovers it.
    Finish(WriteError),
    /// The run or its project file did not close.
    Close(StoreError),
}

impl fmt::Display for FinishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Drain(message) => write!(f, "the drain thread panicked: {message}"),
            Self::Write { lost, .. } => write!(f, "writing the run failed; {} records lost", lost.get()),
            Self::Finish(_) => f.write_str("the run's last seal failed"),
            Self::Close(_) => f.write_str("the run did not close"),
        }
    }
}

impl std::error::Error for FinishError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Drain(_) => None,
            Self::Write { first, .. } => Some(first),
            Self::Finish(e) => Some(e),
            Self::Close(e) => Some(e),
        }
    }
}
