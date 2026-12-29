//! Typed, crash-safe logging for Rust applications.
//!
//! An application logs through the macros of `logweaver_marks`. Each record is a call site's id, a time and the
//! encoded arguments, written to a buffer of the calling thread. A drain hands the buffers to a [`Writer`], which
//! writes them into a run of an eventfull store, in memory or in a project file: a lane per thread and depth, the
//! call sites' definitions and what was lost, on the host's monotonic clock.
//!
//! An application starts all of it in one call and ends it by dropping the guard, or by
//! [`finish`](Logging::finish) to see what went wrong:
//!
//! ```no_run
//! let logging = logweaver::start!("logs/app")?;
//! logweaver_marks::info!("started");
//! logging.finish()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`setup!`] gives the [`Setup`] to change the defaults first. The project is a folder with a piece file for each
//! day; every piece is kept until the application sets a keep time:
//!
//! ```no_run
//! use exact_units::Secs;
//! use logweaver::files::Keep;
//!
//! let logging = logweaver::setup!("logs/app")
//!     .keep(Keep { age_max: Some(Secs::new(14 * 86_400)), ..Keep::default() })
//!     .start()?;
//! # drop(logging);
//! # Ok::<(), logweaver::StartError>(())
//! ```

mod async_spans;
mod clock;
mod cutting;
mod echo;
mod error;
pub mod files;
mod lanes;
mod others;
pub mod peers;
mod place;
pub mod places;
mod privacy;
mod repeats;
pub mod sample;
mod setup;
pub mod tracks;
mod writer;

pub use clock::{HOST_CLOCK, MARKS_CLOCK, UTC_CLOCK, host_clock_key, host_tick};
pub use cutting::{Cutting, TrimError, Trimmer};
pub use echo::{ECHO_END_WAIT_DEFAULT, ECHO_QUEUE_MAX_DEFAULT, Echo};
pub use error::WriteError;
pub use place::{Place, StoreRun};
pub use privacy::PrivacyRules;
pub use repeats::Repeats;
pub use setup::{
    DRAIN_EVERY_DEFAULT, FinishError, INSTANCE_ID_BYTES_MAX, INSTANCES_MAX_DEFAULT, Logging, PassedOver, PassedWhy,
    Producer, RunBefore, Setup, StartError, UNIT_KEEP, UNIT_RUNS_MAX, drop_failures, take_drop_failure,
};
pub use writer::{Settings, Writer, run_options};
