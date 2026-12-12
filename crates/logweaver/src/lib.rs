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
//! let logging = logweaver::start!("app.wwt")?;
//! logweaver_marks::info!("started");
//! logging.finish()?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! [`setup!`] gives the [`Setup`] to change the defaults first.

mod clock;
mod cutting;
mod error;
pub mod files;
pub mod sample;
mod setup;
pub mod tracks;
mod writer;

pub use clock::{HOST_CLOCK, MARKS_CLOCK, UTC_CLOCK};
pub use cutting::{Cutting, TrimError, Trimmer};
pub use error::WriteError;
pub use setup::{
    DRAIN_EVERY_DEFAULT, FinishError, INSTANCE_ID_BYTES_MAX, INSTANCES_MAX_DEFAULT, Logging, Producer, Setup,
    StartError, drop_failures, take_drop_failure,
};
pub use writer::{Settings, Writer, run_options};
