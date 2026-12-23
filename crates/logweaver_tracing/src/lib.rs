//! A `tracing` subscriber and layer that record the spans and events of libraries as logweaver marks.
//!
//! Libraries such as `ww_tape` and `wire_weaver` report through `tracing`. [`MarksSubscriber`] records their spans and
//! events into the same buffers per thread as `logweaver_marks`, so they sit beside the application's own marks on
//! one timeline and leave through the same [`logweaver_marks::Drain`]. [`layer`] records the same within a
//! `tracing_subscriber` stack over a Registry, beside `fmt` and other layers.
//!
//! ```
//! use logweaver_marks::{Filter, Level};
//! use logweaver_tracing::MarksSubscriber;
//!
//! tracing::subscriber::set_global_default(MarksSubscriber::new())?;
//! logweaver_marks::set_filter(Filter::up_to(Level::Debug));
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
//! # Traces
//!
//! A span with a field `traceparent` continues the W3C trace that text names, as of an HTTP request's header; the field
//! is read when the span is made and is not recorded as a value. A span made inside another, or with an explicit
//! parent, belongs to its parent's trace on whatever thread it is entered. A span with neither has no trace, unless
//! [`MarksLayer::traced`] or [`MarksSubscriber::traced`] starts one at each root.
//! [`logweaver_marks::trace::current`] gives the context to hand on.
//!
//! ```
//! use logweaver_marks::trace;
//! # tracing::subscriber::set_global_default(logweaver_tracing::MarksSubscriber::new())?;
//! # logweaver_marks::set_filter(logweaver_marks::Filter::up_to(logweaver_marks::Level::Info));
//!
//! let header = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
//! let handed_on = tracing::info_span!("request", traceparent = header).in_scope(trace::current);
//! let trace_id = trace::parse_traceparent(header).map(|c| c.trace_id);
//! assert_eq!(handed_on.map(|c| c.trace_id), trace_id.ok());
//! # Ok::<(), tracing::subscriber::SetGlobalDefaultError>(())
//! ```
//!
//! # Cost
//!
//! The marks' filter ([`logweaver_marks::Filter`]) selects `tracing`'s callsites by their target and level, as it
//! selects the application's own. Off, the subscriber answers `Interest::never`; with nothing selected, a level hint
//! of off. A `tracing` macro the filter does not select costs what it costs without a subscriber: one relaxed load
//! and a comparison. Each [`logweaver_marks::set_filter`] rebuilds `tracing`'s interest cache, so a callsite turns on
//! or off at once. On, a span's state sits in a slot of the
//! slab of the thread that made it, in atomics: making, entering, leaving, cloning and closing a span take no lock,
//! on its own thread or another. `record` on a span serializes on one lock. A span made while its thread's slab is
//! full, or by a thread past the slabs, is kept under a lock instead.
//!
//! # Values
//!
//! Numbers, booleans, text and bytes are recorded as they are. Values `tracing` hands over as `Debug` or `Display`,
//! the message of an event among them, are formatted, at most [`TEXT_MAX`] bytes on the stack and up to
//! [`logweaver_marks::ARGS_WIDE_MAX`] for a warn or error event and those of [`MarksLayer::long_events`]; a longer text is cut and counted
//! ([`Counts::text_cut`]). An error is recorded with every cause behind it ([`logweaver_marks::Causes`]).
//!
//! # Who may see a value
//!
//! `tracing` has no word for it, so every field is unmarked: its numbers and bools show in every output, its text and
//! bytes only in the run. The message of an event is such text, so an echo to a journal writes its shape,
//! `<text, 40 bytes>`, unless `logweaver::Echo::show_unmarked` is set. `logweaver::PrivacyRules` marks fields by name:
//! a rule `password` = secret keeps that field out of every output. A secret formatted into a message is part of the
//! message: only a rule on `message` hides it.
//!
//! # With other layers
//!
//! [`MarksSubscriber`] owns its span ids, so it does not stack with other subscribers: a process uses it alone, or
//! as the default of the threads that are traced. [`layer`] gives the same recording as a `tracing_subscriber`
//! layer over a Registry, which stacks with `fmt` and other layers:
//!
//! ```
//! use tracing_subscriber::layer::SubscriberExt;
//!
//! let subscriber = tracing_subscriber::registry()
//!     .with(tracing_subscriber::fmt::layer())
//!     .with(logweaver_tracing::layer());
//! tracing::subscriber::set_global_default(subscriber)?;
//! # Ok::<(), tracing::subscriber::SetGlobalDefaultError>(())
//! ```
//!
//! The layer's span ids are the Registry's; it finds each span's state in a table of its own, so a warm span
//! allocates nothing. The marks' filter, the byte budgets per target and the level boosts apply as in the
//! subscriber. The layer comes in two forms:
//!
//! | Form | Filter | `fmt` prints | A span on 1 thread |
//! |---|---|---|---|
//! | [`layer`] | the marks' filter is the stack's global filter | what the marks record | about 90 ns net of the clock; BENCH-1's limit is 100 ns |
//! | [`layer_own_filter`] | the marks' filter is the layer's own ([`MarksFilter`]) | what its own filter selects | about 40 ns more, no limit |
//!
//! Pick [`layer`] unless the console must show what the run leaves out. `tracing`'s per-layer filters cost each
//! span about as much again as the Registry does. `cargo bench -p logweaver_benchmarks --bench tracing_layer`
//! measures [`layer`] against its limits; `--bench tracing_floor` shows both forms beside `tracing`'s own floor.
//!
//! # Beside an `EnvFilter`
//!
//! An application with its own stack keeps it and adds [`layer`]; `logweaver::start!` opens the run beside it. An
//! `EnvFilter` added with `.with(...)` is a global filter as well, so two filters decide for every layer:
//!
//! | Stack | `fmt` prints | The run records |
//! |---|---|---|
//! | `EnvFilter` (`RUST_LOG`), `fmt`, [`layer`] | what both filters select | what both filters select |
//! | `fmt` behind `.with_filter(EnvFilter)`, [`layer_own_filter`] | what `RUST_LOG` selects | what `LOGWEAVER_LOG` selects |
//!
//! With `RUST_LOG=debug` and `LOGWEAVER_LOG=info`, the first stack prints and records info alone; so it does with
//! the two swapped. The second prints debug and records info.

mod callsites;
mod entered;
mod ids;
mod layer;
mod recorder;
mod slots;
mod spans;
mod subscriber;
mod traces;
mod tracked;
mod values;

use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Count, units};

pub use layer::{MarksFilter, MarksLayer, OwnFiltered, layer, layer_own_filter};
pub use logweaver_marks::{Level, TEXT_MAX};
pub use subscriber::MarksSubscriber;

/// Spans open at once at most; a span made past it is not recorded and counted ([`Counts::spans_lost`]).
pub const SPANS_OPEN_MAX: usize = 1 << 20;

/// Spans one thread has entered and not left at most; an enter past it is not recorded and counted.
pub const ENTERED_MAX: usize = 1 << 10;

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
    /// `Debug` and `Display` values cut at [`TEXT_MAX`] bytes, a warn or error event's at
    /// [`logweaver_marks::ARGS_WIDE_MAX`].
    pub text_cut: Count<units::Item, u64>,
    /// Spans, enters and events not recorded: past [`SPANS_OPEN_MAX`] or [`ENTERED_MAX`], or of a callsite past
    /// [`logweaver_marks::CALLSITES_MAX`].
    pub spans_lost: Count<units::Record, u64>,
    /// Parents not named as a cause, as their mark's id did not fit [`logweaver_marks::MarkId::to_bits`].
    pub causes_lost: Count<units::Item, u64>,
}

/// What the subscriber lost since the process started.
pub fn counts() -> Counts {
    Counts {
        text_cut: Count::new(TEXT_CUT.load(Ordering::Relaxed)),
        spans_lost: Count::new(SPANS_LOST.load(Ordering::Relaxed)),
        causes_lost: Count::new(CAUSES_LOST.load(Ordering::Relaxed)),
    }
}
