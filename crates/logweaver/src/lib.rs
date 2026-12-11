//! Typed, crash-safe logging for Rust applications.
//!
//! An application logs through the macros of `logweaver_marks`. Each record is a call site's id, a time and the
//! encoded arguments, written to a buffer of the calling thread. A drain hands the buffers to a [`Writer`], which
//! writes them into a run of an eventfull store, in memory or in a project file: a lane per thread and depth, the
//! call sites' definitions and what was lost, on the host's monotonic clock.

mod clock;
mod error;
pub mod sample;
pub mod tracks;
mod writer;

pub use clock::{HOST_CLOCK, MARKS_CLOCK};
pub use error::WriteError;
pub use writer::{Settings, Writer, run_options};
