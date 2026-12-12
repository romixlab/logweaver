//! One call that starts logging into a run, and the guard that ends it.
//!
//! [`setup!`](crate::setup) names the application from its own Cargo package and gives a [`Setup`] with defaults;
//! [`Setup::start`] opens the run, puts the filter in force and starts the drain thread. The [`Logging`] guard it
//! returns ends both: [`Logging::finish`] returns what went wrong, a drop keeps it ([`take_drop_failure`]).

mod error;
mod logging;
mod producer;

use std::path::PathBuf;

use eventfull_core::{Actor, ActorId};
use eventfull_store::{ProjectOptions, RunFile, RunOptions};
use exact_units::Millis;
use logweaver_marks::{Draining, Filter};

use crate::sample::Probe;
use crate::{Settings, Writer};

pub use error::{FinishError, StartError};
pub use logging::{Logging, drop_failures, take_drop_failure};
pub use producer::Producer;

/// The [`Producer`] of the calling crate: its binary's name, else its package's, and its package's version.
///
/// ```
/// let producer = logweaver::producer!().git_sha("4f2a9c1");
/// # let _ = producer;
/// ```
#[macro_export]
macro_rules! producer {
    () => {
        $crate::Producer::new(
            match ::core::option_env!("CARGO_BIN_NAME") {
                ::core::option::Option::Some(bin) => bin,
                ::core::option::Option::None => ::core::env!("CARGO_PKG_NAME"),
            },
            ::core::env!("CARGO_PKG_NAME"),
            ::core::env!("CARGO_PKG_VERSION"),
        )
    };
}

/// A [`Setup`] of a run in a new project file at `path`, by the calling crate's [`producer!`], with the defaults.
///
/// ```no_run
/// use logweaver_marks::{Filter, Level};
///
/// let logging = logweaver::setup!("app.wwt")
///     .default_filter(Filter::up_to(Level::Info))
///     .start()?;
/// logweaver_marks::info!("started");
/// logging.finish()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[macro_export]
macro_rules! setup {
    ($path:expr $(,)?) => {
        $crate::Setup::new($path, $crate::producer!())
    };
}

/// Starts logging into a new project file at `path` with the defaults: [`setup!`]`(path).start()`.
///
/// ```no_run
/// let _logging = logweaver::start!("app.wwt")?;
/// logweaver_marks::info!("started");
/// # Ok::<(), logweaver::StartError>(())
/// ```
#[macro_export]
macro_rules! start {
    ($path:expr $(,)?) => {
        $crate::setup!($path).start()
    };
}

/// How often the drain thread hands the threads' buffers to the writer, unless [`Setup::drain_every`] says otherwise.
pub const DRAIN_EVERY_DEFAULT: Millis<u64> = Millis::new(10);

/// Where the filter put in force at the start comes from.
#[derive(Clone, Debug)]
enum FilterFrom {
    /// [`logweaver_marks::FILTER_ENV`]'s directives, or this filter when it is not set.
    Env(Filter),
    /// This filter, whatever the environment says.
    Given(Filter),
}

/// What [`Setup::start`] opens and starts: a run in a project file, the filter, the writer and its drain thread.
///
/// [`Setup::new`] fills in the defaults; each method replaces one.
///
/// | Part | Default |
/// |---|---|
/// | filter | [`Filter::from_env`]: `LOGWEAVER_LOG`'s directives, nothing selected when it is not set |
/// | drain period | [`DRAIN_EVERY_DEFAULT`], 10 ms |
/// | writer | [`Settings::default`], no probe sampled |
/// | project | actor 0, the machine's host name, wall times as read |
/// | run | [`RunOptions::live`], with [`crate::run_options`] on top |
pub struct Setup {
    path: PathBuf,
    producer: Producer,
    filter: FilterFrom,
    drain_every: Millis<u64>,
    settings: Settings,
    project: ProjectOptions,
    run: RunOptions,
    probe: Option<Box<dyn Probe>>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("path", &self.path)
            .field("producer", &self.producer)
            .field("filter", &self.filter)
            .field("drain_every", &self.drain_every)
            .field("settings", &self.settings)
            .field("sampled", &self.probe.is_some())
            .finish_non_exhaustive()
    }
}

impl Setup {
    /// A setup of a run by `producer` in a new project file at `path`, with the defaults.
    ///
    /// [`setup!`](crate::setup) makes the producer from the caller's Cargo package.
    pub fn new(path: impl Into<PathBuf>, producer: Producer) -> Self {
        Self {
            path: path.into(),
            producer,
            filter: FilterFrom::Env(Filter::OFF),
            drain_every: DRAIN_EVERY_DEFAULT,
            settings: Settings::default(),
            project: ProjectOptions::new(
                Actor {
                    id: ActorId(0),
                    session: 0,
                },
                machine(),
            ),
            run: RunOptions::live(),
            probe: None,
        }
    }

    /// Puts `filter` in force at the start, whatever `LOGWEAVER_LOG` says.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = FilterFrom::Given(filter);
        self
    }

    /// Puts `filter` in force at the start when `LOGWEAVER_LOG` is not set; its directives win when it is.
    pub fn default_filter(mut self, filter: Filter) -> Self {
        self.filter = FilterFrom::Env(filter);
        self
    }

    /// Drains the threads' buffers every `every`: a longer period needs larger buffers
    /// ([`logweaver_marks::set_thread_buffer`]) to lose nothing.
    pub fn drain_every(mut self, every: Millis<u64>) -> Self {
        self.drain_every = every;
        self
    }

    /// The writer's settings.
    pub fn settings(mut self, settings: Settings) -> Self {
        self.settings = settings;
        self
    }

    /// The options the project file is created with.
    pub fn project_options(mut self, options: ProjectOptions) -> Self {
        self.project = options;
        self
    }

    /// The options the run begins with; [`crate::run_options`] adds the API bundle of `logweaver_core` to them.
    pub fn run_options(mut self, options: RunOptions) -> Self {
        self.run = options;
        self
    }

    /// Samples `probe` into the run, as [`Writer::sample`] does.
    pub fn sample(mut self, probe: impl Probe + 'static) -> Self {
        self.probe = Some(Box::new(probe));
        self
    }

    /// Creates the project file, begins the run in it, puts the filter in force and starts the drain thread.
    ///
    /// The marks are the process's: one guard at a time. A start while another guard lives is refused.
    ///
    /// # Errors
    ///
    /// When a guard lives already, the filter or the producer's version does not parse, the project file exists or
    /// cannot be written, the writer cannot begin, or the thread cannot be started. Nothing is left running then,
    /// and the filter in force before stays.
    pub fn start(self) -> Result<Logging, StartError> {
        let claim = logging::Claim::take()?;
        let filter = match self.filter {
            FilterFrom::Env(default) => Filter::from_env_or(default)?,
            FilterFrom::Given(filter) => filter,
        };
        let record = self.producer.record()?;
        let options = crate::run_options(self.run);
        let run = RunFile::create(&self.path, self.project, &record, options)?;
        let path = run.path().map(PathBuf::from);
        let mut writer = Writer::new(run, self.settings)?;
        if let Some(probe) = self.probe {
            writer = writer.sample(probe)?;
        }
        let before = logweaver_marks::filter();
        logweaver_marks::set_filter(filter);
        match Draining::start(writer, self.drain_every) {
            Ok(draining) => Ok(Logging::new(draining, path, claim)),
            Err(e) => {
                logweaver_marks::set_filter(before);
                Err(StartError::Drain(e))
            }
        }
    }
}

/// The machine's host name, for the project's open entry; `-` where it cannot be read.
fn machine() -> String {
    #[cfg(unix)]
    {
        rustix::system::uname().nodename().to_string_lossy().into_owned()
    }
    #[cfg(not(unix))]
    {
        "-".to_owned()
    }
}
