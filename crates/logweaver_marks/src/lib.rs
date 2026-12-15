//! The hot path of logweaver: marks of an application's own work, kept per thread until a drain takes them.
//!
//! # Marking
//!
//! A kind of mark is declared once, as a `static` [`Callsite`]: its name, level, place and the names and kinds of its
//! fields. A span times a stretch of code from [`span`](fn@span) until its guard drops; an instant marks one point
//! ([`instant`]). Both take typed arguments by field index ([`Marker`]) and may name a mark of another thread as their
//! cause.
//!
//! ```
//! use logweaver_marks::{ArgKind, Callsite, Field, Filter, Level};
//!
//! static READ: Callsite = Callsite::span("store.read")
//!     .with_fields(&[Field::new("piece", ArgKind::U64), Field::new("bytes", ArgKind::U64)])
//!     .at(module_path!(), file!(), line!());
//!
//! logweaver_marks::set_filter(Filter::up_to(Level::Trace));
//! let mut read = logweaver_marks::span(&READ);
//! read.u64(0, 7);
//! // ... the read ...
//! read.u64(1, 4096);
//! drop(read);
//! ```
//!
//! # Logging macros
//!
//! [`error!`] to [`trace!`] log an instant with a message, [`span!`] opens a span and [`event!`] marks an instant,
//! each of a `static` callsite the macro declares in place. Off, a call costs what a mark costs. The field values are
//! evaluated only while the mark is recorded, and are encoded, never formatted.
//!
//! ```
//! use logweaver_marks::{Filter, Level};
//!
//! logweaver_marks::set_filter(Filter::up_to(Level::Trace));
//! let piece = 7_u64;
//! let read = logweaver_marks::span!("store.read", piece, bytes: u64 = 4096);
//! logweaver_marks::debug!("read {piece}", lane = "3");
//! drop(read);
//! ```
//!
//! ## Fields
//!
//! Each macro takes fields after its name or message, separated by commas:
//!
//! | Field | Value | Kind |
//! |---|---|---|
//! | `bytes = n` | `n` | the value's own ([`ArgKind::Any`]) |
//! | `bytes: u64 = n` | `n`, which must fit [`kind::U64`] | `u64` |
//! | `bytes` | the variable `bytes` | the value's own |
//! | `bytes: u64` | the variable `bytes` | `u64` |
//!
//! The kinds are `u64`, `i64`, `f64`, `bool`, `str` and `bytes` ([`FieldValue`] says which types
//! fit each). A field's index is its place in the call; the message's placeholders the call does not list follow, in
//! the message's order, each the variable of its name. A call has at most [`FIELDS_MAX`] fields.
//!
//! A span's field may take the value `_`: it is declared at the start and set at the end, by [`end_span!`], or while
//! the span is open by [`Marker::field`]. A span of a chunk of work ends with the sums of its parts this way:
//!
//! ```
//! let chunk = logweaver_marks::span!("chunk", chunk: u64 = 3, decode_ns: u64 = _);
//! // ... the decode, the inference ...
//! let decode_ns = 1_250_000_u64;
//! logweaver_marks::end_span!(chunk, decode_ns);
//! ```
//!
//! ## Messages
//!
//! A message is text with fields' names in braces, `"read {bytes} bytes"`, and `{{` and `}}` for braces. It is put
//! together when the record is read: a placeholder names a field and has no position or format.
//!
//! # Async spans
//!
//! [`async_span!`] opens a span of work that waits and that no thread owns, such as a call held for an approval. Its
//! guard, [`AsyncSpan`], is `Send`: it crosses `.await` and threads. [`end_span!`] ends it on any thread, with the
//! fields known only then, which the start declares with the value `_`. [`AsyncSpan::in_future`] runs a future in it.
//!
//! ```
//! let call = logweaver_marks::async_span!("mcp.call", tool = "deploy", outcome: str = _);
//! std::thread::spawn(move || {
//!     // ... the answer ...
//!     logweaver_marks::end_span!(call, outcome = "approved");
//! });
//! ```
//!
//! An async span nests in no span, and none nests in it. Its record says how it ended ([`AsyncEnd`]): a guard dropped
//! without an end is recorded as dropped. Those still open are listed ([`open_spans`]), so a writer can tell what
//! work was in flight.
//!
//! # Filtering
//!
//! A [`Filter`] selects the marks recorded by their callsite's target, the module path, and level. It is written as
//! `RUST_LOG` writes directives: `info,ww_tape::read=trace,eventfull_store=off`. Nothing is selected until
//! [`set_filter`] is first called; an application reads its filter from [`FILTER_ENV`] at start and may replace it
//! at any time after:
//!
//! ```no_run
//! use logweaver_marks::Filter;
//!
//! logweaver_marks::set_filter(Filter::from_env()?);
//! // ... later, from the application's own settings ...
//! logweaver_marks::set_filter("debug,ww_tape=warn".parse()?);
//! # Ok::<(), logweaver_marks::FilterError>(())
//! ```
//!
//! Each callsite keeps whether the filter selects it, decided at its first mark. [`set_filter`] decides it again for
//! every callsite seen so far, then runs the hooks of bridges with caches of their own ([`on_replace`]). Each
//! replace is kept as a [`FilterChange`] for the next drain to hand to its sink ([`Sink::filter`]), so that a
//! writer records it in the run.
//!
//! # Boosts
//!
//! A [`Boost`] raises the filter for a time and then ends by itself: the filter in force before comes back. A boost
//! everywhere raises it on every thread; a boost inside spans raises it only inside each span of one name and its
//! children, on the thread that opened the span, and records the span itself. For an async span that is the thread
//! that polls its future, while it polls.
//!
//! ```
//! use exact_units::Millis;
//! use logweaver_marks::{Boost, Filter};
//!
//! logweaver_marks::set_filter("info".parse()?);
//! // ww_tape's reads at trace for 30 s, everywhere.
//! logweaver_marks::boost(Boost::everywhere("ww_tape::read=trace".parse()?, Millis::new(30_000)))?;
//! // The store at debug inside each `tape.read` span, for a minute.
//! logweaver_marks::boost(Boost::in_spans("tape.read", "eventfull_store=debug".parse()?, Millis::new(60_000)))?;
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A boost ends at the first drain at or after its end ([`end_boosts_due`]), or at [`end_boost`]; at most
//! [`BOOSTS_MAX`] are in force at once. Each start and end is kept as a [`BoostChange`] for the next drain to hand to
//! its sink ([`Sink::boost`]). A callsite off by the filter and in no boost's raise costs what it cost before.
//!
//! # Cost
//!
//! Off (the filter does not select the callsite), a mark costs one relaxed load of the callsite's own decision
//! and a comparison. The first mark of a callsite takes the filter's lock once to decide it. On, a span reads the clock twice and appends one record to its thread's buffer under a lock no
//! other thread takes but a drain, about once every [`DRAIN_EVERY`]. A mark allocates nothing once its thread has marked
//! once. A callsite registers itself at its first recorded mark and costs one relaxed load afterwards.
//!
//! An async span on takes the lock of its opening thread's list of open spans twice more. It allocates nothing once
//! that thread had as many open at once before.
//!
//! # Draining
//!
//! A [`Drain`] swaps each thread's buffer for an empty spare of the same capacity and hands the records to a [`Sink`],
//! with the callsites registered since the last drain first. A warm drain allocates nothing. [`Draining`] runs a drain
//! every so often, [`DRAIN_EVERY`] as a rule, on a thread of its own. A buffer full until the next drain drops the record and counts it
//! ([`counts`], [`ThreadInfo::dropped`]); [`set_thread_buffer`] sets the buffers' size.
//!
//! # Budgets
//!
//! The records of each target, a callsite's module path, may take [`TARGET_BUDGET_DEFAULT`] bytes of the threads'
//! buffers in each [`BUDGET_INTERVAL`] ([`set_target_budget`]). Past it, the target's records are dropped until the
//! next interval: one verbose target cannot crowd out the others or flood the run. A drain hands what each target
//! dropped to its sink ([`Sink::over_budget`]). Under budget, a record costs a comparison and a subtraction more, and
//! a thread takes a share of a target's budget once per few KiB of its records.
//!
//! # Time
//!
//! Times are ns since the marks' epoch ([`epoch`]), an `Instant` read once per process when marks are first turned on
//! or read. On Linux that is the monotonic clock: a writer maps the epoch onto the host's clock with an error bound,
//! so the runs of processes on one host line up.
//!
//! # Threads
//!
//! The guards of [`span!`] are not `Send`: a span starts and ends on one thread, so spans of one thread nest, and the spans of
//! one thread at one depth never overlap. Work that crosses threads is an [async span](#async-spans); work handed to another thread names its cause instead
//! ([`Marker::id`], [`Marker::caused_by`]). A thread whose marks would feed back into its own writes holds a [`suppress`]
//! guard; [`Drain::drain`] holds one while it runs.

mod args;
mod async_span;
mod boost;
mod budget;
mod callsite;
mod clock;
mod drain;
#[cfg(feature = "fakes")]
pub mod fakes;
mod filter;
mod fit;
mod gauge;
mod macros;
mod mark;
mod open;
mod record;
mod text;
mod thread;

use exact_units::{Bytes, Millis};

pub use args::{Arg, Value};
pub use async_span::{AsyncSpan, async_span, async_span_with};
pub use boost::{
    ActiveBoost, BOOST_CHANGES_MAX, BOOST_LASTING_MAX, BOOSTS_MAX, Boost, BoostChange, BoostError, BoostId, boost,
    boost_from, boosts, end_boost, end_boosts_due,
};
pub use budget::{
    BUDGET_INTERVAL, OTHER_TARGETS, OverBudget, TARGET_BUDGET_DEFAULT, TARGETS_MAX, set_target_budget, target_budget,
};
pub use callsite::{ArgKind, Callsite, CallsiteId, Field, MarkKind, callsite};
pub use clock::{epoch, now};
pub use drain::{Counts, Drain, Draining, Sink, counts};
pub use filter::{
    DIRECTIVES_MAX, FILTER_CHANGES_MAX, FILTER_ENV, FILTER_TEXT_MAX, Filter, FilterChange, FilterError, FilterOrigin,
    HOOKS_MAX, filter, max_level, max_level_boosted, on_replace, selects, set_filter, set_filter_from,
};
pub use fit::{FieldValue, kind};
pub use gauge::{Gauge, Pulled, pull};
pub use logweaver_core::Level;
pub use mark::{
    EndSpan, InstantMark, MARK_ID_SEQ_WIDTH, MARK_ID_THREAD_WIDTH, MarkId, Marker, Span, Suppressed, instant, span,
    span_with, suppress,
};
pub use open::{OpenSpan, open_spans};
pub use record::{Args, AsyncEnd, Mark, Records};
pub use text::{TEXT_MAX, Text};
pub use thread::{ThreadId, ThreadInfo, set_thread_buffer, thread_buffer};

/// The proc macros the logging macros expand through; not an API of its own.
#[doc(hidden)]
pub use logweaver_macros as __macros;

/// Bytes a thread's buffer holds between two drains unless [`set_thread_buffer`] says otherwise: about 6 000 spans
/// with a few numbers each.
pub const THREAD_BUFFER_DEFAULT: Bytes<u32> = Bytes::new(256 << 10);

/// Bytes of arguments one mark carries, a warn or error mark's aside; text or bytes past it are cut to fit, another
/// argument past it is lost, and either is counted ([`Counts::args_lost`]).
pub const ARGS_MAX: Bytes<u8> = Bytes::new(128);

/// Bytes of arguments a warn or error mark carries, other than an async span.
///
/// Past [`ARGS_MAX`], they move to a heap buffer, on that cold path only. It is the most a record's 1-byte length of
/// its arguments holds.
pub const ARGS_WIDE_MAX: Bytes<u8> = Bytes::new(255);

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

/// Async spans listed as open per thread that opened them ([`open_spans`]); one past it is recorded at its end all
/// the same, and counted ([`Counts::unlisted`]).
pub const OPEN_SPANS_MAX: u16 = 1024;

/// How often to drain: [`THREAD_BUFFER_DEFAULT`] holds a thread's marks of this long at 600 000 spans a second.
pub const DRAIN_EVERY: Millis<u64> = Millis::new(10);
