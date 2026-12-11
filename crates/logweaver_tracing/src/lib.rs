//! A `tracing` subscriber that records the spans and events of libraries as logweaver marks.
//!
//! Libraries such as `ww_tape` and `wire_weaver` report through `tracing`. [`MarksSubscriber`] records their spans and
//! events into the same buffers per thread as `logweaver_marks`, so they sit beside the application's own marks on
//! one timeline and leave through the same [`logweaver_marks::Drain`].
//!
//! ```
//! use logweaver_tracing::{Level, MarksSubscriber};
//!
//! tracing::subscriber::set_global_default(MarksSubscriber::new())?;
//! logweaver_tracing::set_level(Some(Level::Debug));
//! let read = tracing::info_span!("read", piece = 7_u64).entered();
//! tracing::debug!(bytes = 4096_u64, "read a piece");
//! drop(read);
//! # Ok::<(), tracing::subscriber::SetGlobalDefaultError>(())
//! ```
//!
//! # Callsites
//!
//! Each `tracing` callsite becomes one [`logweaver_marks::Callsite`] the first time it is registered: its name,
//! level, target, file, line and field names, every field of [`logweaver_marks::ArgKind::Any`]. A drain hands its
//! definition once, before its first record. Spans become spans and events become instants.
//!
//! # Spans
//!
//! A span is recorded from each enter to the matching exit, on the thread that entered it: a span entered and left
//! once, as sync code does, is one mark; an instrumented future polled five times is five. Each record carries the
//! span's fields as recorded before its exit.
//!
//! A span's parent shows in its depth when the parent encloses it on the same thread. Otherwise, as for a task
//! spawned from inside a span or a span with an explicit parent, the record names the parent's latest mark as its
//! cause ([`logweaver_marks::Marker::caused_by`]). `follows_from` links are not recorded.
//!
//! # Cost
//!
//! Off ([`set_level`] `None`, the default), the subscriber answers `Interest::never` and a level hint of off, so a
//! `tracing` macro costs what it costs without a subscriber: one relaxed load and a comparison. [`set_level`]
//! rebuilds `tracing`'s interest cache, so a callsite turns on or off at once. On, a span's state sits in a slot of the
//! slab of the thread that made it, in atomics: making, entering, leaving, cloning and closing a span take no lock,
//! on its own thread or another. `record` on a span serializes on one lock. A span made while its thread's slab is
//! full, or by a thread past the slabs, is kept under a lock instead.
//!
//! # Values
//!
//! Numbers, booleans, text and bytes are recorded as they are. Values `tracing` hands over as `Debug` or `Display`,
//! the message of an event among them, are formatted into a buffer on the stack, at most [`TEXT_MAX`] bytes; a
//! longer text is cut and counted ([`Counts::text_cut`]).
//!
//! # With other subscribers
//!
//! The subscriber owns its span ids, so it does not stack with `tracing_subscriber`'s fmt layer or registry yet. A
//! process uses it alone, or as the default of the threads that are traced.

mod callsites;
mod entered;
mod ids;
mod slots;
mod spans;
mod subscriber;
mod values;

use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Bytes, Count, units};

pub use logweaver_marks::Level;
pub use subscriber::MarksSubscriber;

/// Bytes of one `Debug` or `Display` value's text at most; past it, the text is cut and counted.
pub const TEXT_MAX: Bytes<u8> = Bytes::new(120);

/// Spans open at once at most; a span made past it is not recorded and counted ([`Counts::spans_lost`]).
pub const SPANS_OPEN_MAX: usize = 1 << 20;

/// Spans one thread has entered and not left at most; an enter past it is not recorded and counted.
pub const ENTERED_MAX: usize = 1 << 10;

/// Turns marks on up to `level`, or off with `None`, and rebuilds `tracing`'s interest cache to match.
///
/// Use it instead of [`logweaver_marks::set_level`] while a [`MarksSubscriber`] is installed: `tracing` caches each
/// callsite's interest, and only a rebuild makes a callsite turned off by the cache record again.
pub fn set_level(level: Option<Level>) {
    logweaver_marks::set_level(level);
    tracing_core::callsite::rebuild_interest_cache();
}

static TEXT_CUT: AtomicU64 = AtomicU64::new(0);
static SPANS_LOST: AtomicU64 = AtomicU64::new(0);
static CAUSES_LOST: AtomicU64 = AtomicU64::new(0);

#[cold]
pub(crate) fn count_text_cut() {
    TEXT_CUT.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_span_lost() {
    SPANS_LOST.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_cause_lost() {
    CAUSES_LOST.fetch_add(1, Ordering::Relaxed);
}

/// What the subscriber lost since the process started, beside what [`logweaver_marks::counts`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// `Debug` and `Display` values cut at [`TEXT_MAX`] bytes.
    pub text_cut: Count<units::Item, u64>,
    /// Spans, enters and events not recorded: past [`SPANS_OPEN_MAX`] or [`ENTERED_MAX`], or of a callsite past
    /// [`logweaver_marks::CALLSITES_MAX`].
    pub spans_lost: Count<units::Record, u64>,
    /// Parents not named as a cause, as their mark's id did not fit [`logweaver_marks::MarkId::to_bits`].
    pub causes_lost: Count<units::Item, u64>,
}

/// What the subscriber lost since the process started.
// spirit-level: allow(near-duplicate-fns) the counters of this crate, read as logweaver_marks reads its own; a shared reader would tie the two crates' counts together
pub fn counts() -> Counts {
    Counts {
        text_cut: Count::new(TEXT_CUT.load(Ordering::Relaxed)),
        spans_lost: Count::new(SPANS_LOST.load(Ordering::Relaxed)),
        causes_lost: Count::new(CAUSES_LOST.load(Ordering::Relaxed)),
    }
}
