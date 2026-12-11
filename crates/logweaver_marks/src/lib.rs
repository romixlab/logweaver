//! The hot path of logweaver: marks of an application's own work, kept per thread until a drain takes them.
//!
//! # Marking
//!
//! A kind of mark is declared once, as a `static` [`Callsite`]: its name, level, place and the names and kinds of its
//! fields. A span times a stretch of code from [`span`] until its guard drops; an instant marks one point
//! ([`instant`]). Both take typed arguments by field index ([`Marker`]) and may name a mark of another thread as their
//! cause.
//!
//! ```
//! use logweaver_marks::{ArgKind, Callsite, Field, Level};
//!
//! static READ: Callsite = Callsite::span("store.read")
//!     .with_fields(&[Field::new("piece", ArgKind::U64), Field::new("bytes", ArgKind::U64)])
//!     .at(module_path!(), file!(), line!());
//!
//! logweaver_marks::set_level(Some(Level::Trace));
//! let mut read = logweaver_marks::span(&READ);
//! read.u64(0, 7);
//! // ... the read ...
//! read.u64(1, 4096);
//! drop(read);
//! ```
//!
//! # Cost
//!
//! Off ([`set_level`] `None`, the default, or the callsite's level above the one set), a mark costs one relaxed load
//! and a comparison. On, a span reads the clock twice and appends one record to its thread's buffer under a lock no
//! other thread takes but a drain, about once every [`DRAIN_EVERY`]. A mark allocates nothing once its thread has marked
//! once. A callsite registers itself at its first recorded mark and costs one relaxed load afterwards.
//!
//! # Draining
//!
//! A [`Drain`] swaps each thread's buffer for an empty spare of the same capacity and hands the records to a [`Sink`],
//! with the callsites registered since the last drain first. A warm drain allocates nothing. [`Draining`] runs a drain
//! every so often, [`DRAIN_EVERY`] as a rule, on a thread of its own. A buffer full until the next drain drops the record and counts it
//! ([`counts`], [`ThreadInfo::dropped`]); [`set_thread_buffer`] sets the buffers' size.
//!
//! # Time
//!
//! Times are ns since the marks' epoch ([`epoch`]), an `Instant` read once per process when marks are first turned on
//! or read. On Linux that is the monotonic clock: a writer maps the epoch onto the host's clock with an error bound,
//! so the runs of processes on one host line up.
//!
//! # Threads
//!
//! Span guards are not `Send`: a span starts and ends on one thread, so spans of one thread nest, and the spans of
//! one thread at one depth never overlap. Work handed to another thread names its cause instead
//! ([`Marker::id`], [`Marker::caused_by`]). A thread whose marks would feed back into its own writes holds a [`suppress`]
//! guard; [`Drain::drain`] holds one while it runs.

mod args;
mod callsite;
mod clock;
mod drain;
#[cfg(feature = "fakes")]
pub mod fakes;
mod gauge;
mod mark;
mod record;
mod thread;

use exact_units::{Bytes, Millis};

pub use args::{Arg, Value};
pub use callsite::{ArgKind, Callsite, CallsiteId, Field, MarkKind, callsite};
pub use clock::{epoch, now};
pub use drain::{Counts, Drain, Draining, Sink, counts};
pub use gauge::{Gauge, Pulled, pull};
pub use logweaver_core::Level;
pub use mark::{InstantMark, MarkId, Marker, Span, Suppressed, instant, level, set_level, span, suppress};
pub use record::{Args, Mark, Records};
pub use thread::{ThreadId, ThreadInfo, set_thread_buffer, thread_buffer};

/// Bytes a thread's buffer holds between two drains unless [`set_thread_buffer`] says otherwise: about 6 000 spans
/// with a few numbers each.
pub const THREAD_BUFFER_DEFAULT: Bytes<u32> = Bytes::new(256 << 10);

/// Bytes of arguments one mark carries; an argument past it is lost and counted ([`Counts::args_lost`]).
pub const ARGS_MAX: Bytes<u8> = Bytes::new(128);

/// Fields a callsite declares at most; an argument of a field past it is lost and counted.
///
/// It is [`logweaver_core::FIELDS_MAX`], as many as an argument's tag can name.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the assert proves the value fits a u8, and `u8::try_from` is not const"
)]
pub const FIELDS_MAX: u8 = {
    assert!(
        logweaver_core::FIELDS_MAX <= u8::MAX as usize,
        "a field index fits a u8"
    );
    logweaver_core::FIELDS_MAX as u8
};

/// Callsites registered at most; marks of a callsite past it are lost and counted ([`Counts::unregistered`]).
pub const CALLSITES_MAX: usize = 1 << 16;

/// How often to drain: [`THREAD_BUFFER_DEFAULT`] holds a thread's marks of this long at 600 000 spans a second.
pub const DRAIN_EVERY: Millis<u64> = Millis::new(10);
