//! One call that starts logging into a run, and the guard that ends it.
//!
//! [`setup!`](crate::setup) names the application from its own Cargo package and gives a [`Setup`] with defaults;
//! [`Setup::start`] opens the application's project, begins a run in it, puts the filter in force and starts the
//! drain thread. The [`Logging`] guard it returns ends both: [`Logging::finish`] returns what went wrong, a drop keeps
//! it ([`take_drop_failure`]).

mod error;
mod instance;
pub(crate) mod logging;
mod passed;
mod producer;
mod rolls;

use std::num::{NonZeroU16, NonZeroU32};
use std::path::{Path, PathBuf};

use eventfull_core::{Actor, ActorId, RunRecordOwned};
use eventfull_store::{Outlasts, ProjectLayout, ProjectOptions, RunOptions, StoreError};
use exact_units::{Bytes, Millis, Secs};
use logweaver_core::Instance;
use logweaver_marks::{Draining, Filter};
use shrink_wrap::prelude::*;
use ww_tape::CutPolicy;

use crate::files::{Cut, CutRule, Keep, KeepRule, NowSource};
use crate::places::{Env, PlaceError};
use crate::sample::Probe;
use crate::{Cutting, Echo, PrivacyRules, Settings, Writer};

pub use error::{FinishError, StartError};
pub use instance::{INSTANCE_ID_BYTES_MAX, INSTANCES_MAX_DEFAULT};
pub use logging::{Logging, drop_failures, take_drop_failure};
use passed::PASSED_MAX;
pub use passed::{PassedOver, PassedWhy};
pub use producer::Producer;
pub use rolls::{RunBefore, UNIT_RUNS_MAX};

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

/// A [`Setup`] of a run in the project at `path`, by the calling crate's [`producer!`], with the defaults.
///
/// ```no_run
/// use logweaver_marks::{Filter, Level};
///
/// let logging = logweaver::setup!("logs/app")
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

/// Starts logging into the project at `path` with the defaults: [`setup!`]`(path).start()`.
///
/// ```no_run
/// let _logging = logweaver::start!("logs/app")?;
/// logweaver_marks::info!("started");
/// # Ok::<(), logweaver::StartError>(())
/// ```
#[macro_export]
macro_rules! start {
    ($path:expr $(,)?) => {
        $crate::setup!($path).start()
    };
}

/// A [`Setup`] of a run of the program named `unit`, in its standard place, by the calling crate's [`producer!`]:
/// [`Setup::unit`].
///
/// ```no_run
/// let _logging = logweaver::unit!("backupd")?.start()?;
/// logweaver_marks::info!("started");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[macro_export]
macro_rules! unit {
    ($unit:expr $(,)?) => {
        $crate::Setup::unit($unit, $crate::producer!(), &$crate::places::Env::from_process())
    };
}

/// What a program in its standard place keeps unless it says otherwise: 30 days, and 512 MiB at most.
pub const UNIT_KEEP: Keep = Keep {
    age_max: Some(Secs::new(30 * 86_400)),
    bytes_max: Some(Bytes::new(512 << 20)),
    pieces_max: None,
};

/// Bytes of an [`Instance`]'s fixed fields, past its id.
const INSTANCE_BYTES_FIXED: usize = 16;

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

/// What [`Setup::start`] opens and starts: a run in the application's project, the filter, the writer and its drain
/// thread.
///
/// The project is a folder of piece files, one piece per day by default: `logs/app/00000003-2026-12-12.wwt`. A start
/// opens the project when it exists, else creates it, and begins a new run in it, so the runs of one application
/// follow each other in one project. One process writes a project at a time: a start takes the first project no other
/// process holds, `logs/app`, then `logs/app_1`, `logs/app_2` and on; with an instance id
/// ([`Self::instance`]), `logs/app-id`, then `logs/app-id_1` and on. The run records which ([`Instance`]), and
/// [`Logging::path`] names the project taken.
///
/// A program in its standard place ([`Setup::unit`]) may run for one log line, thousands of times a day. Its project
/// takes [`UNIT_RUNS_MAX`] runs; the next start begins `log+1` beside it ([`Self::runs_max`]). A run in progress keeps
/// its project.
///
/// [`Setup::new`] fills in the defaults; each method replaces one.
///
/// | Part | Default |
/// |---|---|
/// | filter | [`Filter::from_env`]: `LOGWEAVER_LOG`'s directives, nothing selected when it is not set |
/// | drain period | [`DRAIN_EVERY_DEFAULT`], 10 ms |
/// | writer | [`Settings::default`], no probe sampled |
/// | cut | [`Cut::default`]: at the machine's midnight and at 64 MiB |
/// | keep | [`Keep::default`]: every piece |
/// | privacy | what each callsite marks, no rule by field name: [`Self::privacy`] |
/// | echo | none: [`Self::echo`] writes records as text lines to stdout |
/// | runs per project | no limit; [`UNIT_RUNS_MAX`] for a unit |
/// | outlasts | as the run's options say, a power failure; the process alone for a unit: [`Self::outlasts`] |
/// | instances | none named, [`INSTANCES_MAX_DEFAULT`] projects tried |
/// | project | piece files, actor 0, the machine's host name, wall times as read |
/// | run | [`RunOptions::live`] with no cut of its own, and [`crate::run_options`] on top |
pub struct Setup {
    path: PathBuf,
    /// Whether the project lies in its unit's folder: a start makes the folder, and a trim counts all projects in it.
    in_unit: bool,
    producer: Producer,
    filter: FilterFrom,
    drain_every: Millis<u64>,
    settings: Settings,
    cutting: Cutting,
    instance: Option<String>,
    instances_max: NonZeroU16,
    runs_max: Option<NonZeroU32>,
    outlasts: Option<Outlasts>,
    project: ProjectOptions,
    run: RunOptions,
    probe: Option<Box<dyn Probe>>,
    privacy: PrivacyRules,
    echo: Option<Echo>,
}

impl std::fmt::Debug for Setup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Setup")
            .field("path", &self.path)
            .field("producer", &self.producer)
            .field("filter", &self.filter)
            .field("drain_every", &self.drain_every)
            .field("settings", &self.settings)
            .field("instance", &self.instance)
            .field("instances_max", &self.instances_max)
            .field("runs_max", &self.runs_max)
            .field("outlasts", &self.outlasts)
            .field("sampled", &self.probe.is_some())
            .field("privacy", &self.privacy)
            .field("echo", &self.echo)
            .finish_non_exhaustive()
    }
}

impl Setup {
    /// A setup of a run by `producer` in the project at `path`, a folder, with the defaults.
    ///
    /// [`setup!`](crate::setup) makes the producer from the caller's Cargo package.
    pub fn new(path: impl Into<PathBuf>, producer: Producer) -> Self {
        let mut project = ProjectOptions::new(
            Actor {
                id: ActorId(0),
                session: 0,
            },
            machine(),
        );
        project.layout = ProjectLayout::Pieces;
        let mut run = RunOptions::live();
        // the writer cuts by its Cut, which labels each piece and trims after it
        run.cut = CutPolicy::default();
        Self {
            path: path.into(),
            in_unit: false,
            producer,
            filter: FilterFrom::Env(Filter::OFF),
            drain_every: DRAIN_EVERY_DEFAULT,
            settings: Settings::default(),
            cutting: Cutting::default(),
            instance: None,
            instances_max: INSTANCES_MAX_DEFAULT,
            runs_max: None,
            outlasts: None,
            project,
            run,
            probe: None,
            privacy: PrivacyRules::new(),
            echo: None,
        }
    }

    /// A setup of a run by `producer` in the standard place of the program named `unit`, as `env` gives it
    /// ([`Env::project`]), so a reader finds its log by the name alone.
    ///
    /// It keeps [`UNIT_KEEP`], counted over all projects of the unit. Its project takes [`UNIT_RUNS_MAX`] runs
    /// ([`Self::runs_max`]), and its runs end without waiting for the disk ([`Self::outlasts`]).
    ///
    /// The start makes the unit's folder when it is missing, open to its user alone.
    ///
    /// [`unit!`](crate::unit) takes the producer from the caller's Cargo package and the process's environment.
    ///
    /// # Errors
    ///
    /// When `unit` names no folder alone, or the environment gives no place.
    pub fn unit(unit: &str, producer: Producer, env: &Env) -> Result<Self, PlaceError> {
        let mut setup = Self::new(env.project(unit)?, producer).keep(UNIT_KEEP);
        setup.in_unit = true;
        setup.runs_max = Some(UNIT_RUNS_MAX);
        setup.outlasts = Some(Outlasts::Process);
        Ok(setup)
    }

    /// Writes instance `id`'s own project, `path-id`, so a restart of the instance continues it. When another
    /// process holds it, the start takes `path-id_1`, `path-id_2` and on, and the run records it.
    ///
    /// `id` holds ASCII letters, digits, `.`, `_` and `-`, at most [`INSTANCE_ID_BYTES_MAX`] bytes; another is
    /// refused at the start ([`StartError::Instance`]).
    pub fn instance(mut self, id: impl Into<String>) -> Self {
        self.instance = Some(id.into());
        self
    }

    /// Takes the next project at the start until other processes hold `max` of them, the first included; the start is
    /// then refused ([`StartError::Held`]).
    ///
    /// A project passed over for what it holds ([`PassedOver`]) is not counted.
    pub fn instances_max(mut self, max: NonZeroU16) -> Self {
        self.instances_max = max;
        self
    }

    /// Begins the next project once one holds `max` runs, `None` for never: `path+1`, `path+2` and on, each beside the
    /// one before, for a program that starts often. A start reads what the runs before it left in its project, so its
    /// time grows with them.
    ///
    /// The keep rule counts all projects of a unit ([`Self::unit`]), and only the one written of a project at a path of
    /// your own.
    pub fn runs_max(mut self, max: Option<NonZeroU32>) -> Self {
        self.runs_max = max;
        self
    }

    /// What the run's end waits for, in place of what [`Self::run_options`] says.
    ///
    /// With [`Outlasts::Process`] it does not wait for the disk, which takes most of a short run's time. A power
    /// failure may then take the newest runs; a record at the error level is waited for all the same.
    pub fn outlasts(mut self, outlasts: Outlasts) -> Self {
        self.outlasts = Some(outlasts);
        self
    }

    /// Cuts the project into a new piece as `cut` says.
    pub fn cut(self, cut: Cut) -> Self {
        self.cut_rule(cut)
    }

    /// Keeps the pieces `keep` keeps: the writer trims the oldest others after each cut, and as it begins the next
    /// project of a unit.
    pub fn keep(self, keep: Keep) -> Self {
        self.keep_rule(keep)
    }

    /// Cuts the project into a new piece as the application's own rule says.
    pub fn cut_rule(mut self, rule: impl CutRule + 'static) -> Self {
        self.cutting = self.cutting.cut(rule);
        self
    }

    /// Keeps the pieces the application's own rule keeps.
    pub fn keep_rule(mut self, rule: impl KeepRule + 'static) -> Self {
        self.cutting = self.cutting.keep(rule);
        self
    }

    /// Decides the cuts and trims by the time `now` gives, in place of the system's: a test's clock.
    pub fn now(mut self, now: impl NowSource + 'static) -> Self {
        self.cutting = self.cutting.now(now);
        self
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

    /// The options the project is opened or created with. Its layout stays piece files, its first piece is named by
    /// the cut rule's label, and a clock given to [`Self::now`] dates its entries.
    pub fn project_options(mut self, options: ProjectOptions) -> Self {
        self.project = ProjectOptions {
            layout: ProjectLayout::Pieces,
            ..options
        };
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

    /// Marks the fields `rules` name, in the callsites that carry no mark of their own, such as those of `tracing` and
    /// `log`: a secret one is never written, and the echo follows the marks.
    pub fn privacy(mut self, rules: PrivacyRules) -> Self {
        self.privacy = rules;
        self
    }

    /// Echoes the records `echo` selects as text lines into its output, stdout for a journal ([`Echo::stdout`]).
    pub fn echo(mut self, echo: Echo) -> Self {
        self.echo = Some(echo);
        self
    }

    /// Opens the application's project, or creates it, begins a run in it, puts the filter in force and starts the
    /// drain thread.
    ///
    /// The marks are the process's: one guard at a time. A start while another guard lives is refused.
    ///
    /// A project that cannot be opened for what it holds, and one that a build with another file format began, is left
    /// as it is, and the next one is taken: [`Logging::passed_over`].
    ///
    /// # Errors
    ///
    /// When a guard lives already, the filter, the producer's version or the instance id does not parse, other
    /// processes hold every project tried, the system refuses to open or write a project, the writer cannot begin, or
    /// the thread cannot be started. Nothing is left running then, and the filter in force before stays.
    pub fn start(self) -> Result<Logging, StartError> {
        let claim = logging::Claim::take()?;
        let filter = match self.filter {
            FilterFrom::Env(default) => Filter::from_env_or(default)?,
            FilterFrom::Given(filter) => filter,
        };
        let id = self.instance.as_deref();
        if let Some(id) = id {
            instance::check_id(id)?;
        }
        let mut record = self.producer.record()?;
        let mut options = crate::run_options(self.run);
        if let Some(outlasts) = self.outlasts {
            options.outlasts = outlasts;
        }
        let syncs_errors = options.outlasts == Outlasts::Process;
        let mut project = self.project.clone();
        project.label = self.cutting.label_now();
        if let Some(wall) = self.cutting.wall_clock() {
            project.wall = wall;
        }
        if self.in_unit {
            make_folder(&self.path)?;
        }
        let place = Place {
            path: &self.path,
            id,
            instances_max: self.instances_max,
            runs_max: self.runs_max,
        };
        let (rolls::Begun { run, created, before }, passed) = place.begin(&project, &mut record, &options)?;
        let path = run.path().map(PathBuf::from);
        let mut cutting = self.cutting;
        if self.in_unit
            && let Some(path) = &path
        {
            cutting = cutting.unit(path.clone());
            if created {
                cutting = cutting.trim_first();
            }
        }
        let mut writer = Writer::new(run, self.settings)?
            .privacy(self.privacy)
            .cutting(cutting)?;
        if syncs_errors {
            writer = writer.sync_errors();
        }
        if let Some(probe) = self.probe {
            writer = writer.sample(probe)?;
        }
        if let Some(echo) = self.echo {
            writer = writer.echo(echo)?;
        }
        let trimmer = writer.trimmer();
        let unmatched = writer.unmatched();
        let filter_before = logweaver_marks::filter();
        logweaver_marks::set_filter(filter);
        match Draining::start(writer, self.drain_every) {
            Ok(draining) => {
                passed.iter().for_each(PassedOver::log);
                let told = logging::Told {
                    path,
                    before,
                    passed,
                    trimmer,
                    unmatched,
                };
                Ok(Logging::new(draining, told, claim))
            }
            Err(e) => {
                logweaver_marks::set_filter(filter_before);
                Err(StartError::Drain(e))
            }
        }
    }
}

/// Makes the folder that the project at `path` lies in, and those above it, when missing: open to the user alone, as
/// the XDG base directory rules ask of a state folder. One there already keeps its mode.
fn make_folder(path: &Path) -> Result<(), StoreError> {
    let Some(folder) = path.parent() else {
        return Ok(());
    };
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder).map_err(|error| StoreError::Io {
        what: "make the unit's folder",
        path: folder.to_owned(),
        error,
    })
}

/// Where a start looks for its project.
struct Place<'a> {
    path: &'a Path,
    id: Option<&'a str>,
    instances_max: NonZeroU16,
    runs_max: Option<NonZeroU32>,
}

impl Place<'_> {
    /// Begins the run of `record` in the first project that no other process holds and this build can go on in, and
    /// the projects passed over for what they hold. The record's application item says how many lie before it.
    fn begin(
        &self,
        project: &ProjectOptions,
        record: &mut RunRecordOwned,
        options: &RunOptions,
    ) -> Result<(rolls::Begun, Vec<PassedOver>), StartError> {
        let names = match self.runs_max {
            Some(_) => rolls::names(self.path)?,
            None => Vec::new(),
        };
        let project = &options.project(project.clone());
        let mut passed = Vec::new();
        let mut held = 0_u16;
        let tries_max = self.instances_max.get().saturating_add(PASSED_MAX);
        for (fallback, path) in instance::candidates(self.path, self.id, tries_max) {
            record.application = Some(instance_item(Instance { id: self.id, fallback })?);
            let wanted = rolls::Wanted {
                record,
                project,
                run: options,
                runs_max: self.runs_max,
            };
            let begun = if self.runs_max.is_some() {
                rolls::begin(&path, &names, &wanted, &mut passed)?
            } else {
                match rolls::look(&path, &wanted)? {
                    rolls::Look::Begun(begun) => Some(begun),
                    rolls::Look::Passed(project) => {
                        passed.push(project);
                        continue;
                    }
                    rolls::Look::Held | rolls::Look::Full(_) => None,
                }
            };
            if let Some(begun) = begun {
                return Ok((begun, passed));
            }
            held = held.saturating_add(1);
            if held >= self.instances_max.get() {
                break;
            }
        }
        Err(if passed.is_empty() {
            StartError::Held {
                tried: self.instances_max,
            }
        } else {
            StartError::NoneOpened { held, passed }
        })
    }
}

/// `instance` as the run record's application item.
fn instance_item(instance: Instance<'_>) -> Result<ww_tape::TypedItemOwned, StartError> {
    let size = instance.id.map_or(0, str::len).saturating_add(INSTANCE_BYTES_FIXED);
    let mut buf = vec![0; size];
    let value = instance
        .to_ww_bytes(&mut buf)
        .map_err(|e| StartError::Write(e.into()))?
        .to_vec();
    Ok(ww_tape::TypedItemOwned {
        ty: crate::tracks::core_type("Instance"),
        value,
    })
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
