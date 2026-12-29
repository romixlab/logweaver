//! A `log::Log` that records the log calls of libraries as logweaver marks.
//!
//! Many libraries report through the `log` facade. [`init`] installs [`MarksLogger`] as the process's logger: each
//! `log` record becomes an instant in the same buffers per thread as the application's own marks, on one timeline,
//! and leaves through the same [`logweaver_marks::Drain`].
//!
//! ```
//! use logweaver_marks::{Filter, Level};
//!
//! logweaver_log::init()?;
//! logweaver_marks::set_filter(Filter::up_to(Level::Debug));
//! log::info!("connected to {}", "store");
//! log::debug!(bytes = 4096_u64; "read a piece");
//! # Ok::<(), log::SetLoggerError>(())
//! ```
//!
//! # Callsites
//!
//! `log` names no callsite: each site, its target, file, line and level, becomes one
//! [`logweaver_marks::Callsite`] at its first record. A drain hands its definition once, before its first record.
//!
//! - A message without arguments (`log::info!("connected")`) is static: it is the callsite's message and name, and
//!   no record carries it.
//! - A message with arguments is formatted into the record's first field, `message`, at most
//!   [`logweaver_marks::TEXT_MAX`] bytes, a warn or error record's [`logweaver_marks::ARGS_WIDE_MAX`]; a longer one is cut and counted ([`Counts::text_cut`]). The callsite is
//!   named `log`, its message `{message}`.
//! - Key-values (`log::info!(bytes = 4096; "...")`) are fields of the callsite, named by their keys at its first
//!   record. Numbers, booleans and text are recorded as they are; other values are formatted as the message is. A
//!   later record whose key the callsite does not have loses that value, counted ([`Counts::fields_lost`]).
//!
//! A record made inside a span of the same thread, the application's own or a `tracing` span recorded by
//! `logweaver_tracing`, shows in its depth.
//!
//! # Who may see a value
//!
//! `log` has no word for it, so every field is unmarked: its numbers and bools show in every output, its text only in
//! the run. A formatted message is such text, so an echo to a journal writes its shape, `<text, 40 bytes>`, unless
//! `logweaver::Echo::show_unmarked` is set. `logweaver::PrivacyRules` marks fields by name: a rule `password` = secret
//! keeps that key out of every output. A secret formatted into a message is part of the message: only a rule on
//! `message` hides it. That rule leaves a static message as it is, in the definition, the echo and its count lines: it
//! is text of the source and holds no value.
//!
//! # Filter and cost
//!
//! The marks' filter ([`logweaver_marks::set_filter`]), the byte budgets per target and the level boosts decide
//! which records are kept, as for the application's own marks. `log`'s global maximum level follows the filter:
//! [`init`] sets it to [`logweaver_marks::max_level_boosted`] and again after each replace of the filter and each
//! start and end of a boost. A `log` call finer than every selected level costs one relaxed load and a comparison,
//! as `log` makes it.
//!
//! A call that passes that check finds its callsite in a cache of its thread, by the addresses of its file and
//! target, and checks the callsite's own decision. A record whose file is not static, made by hand with
//! `log::RecordBuilder`, finds its callsite in a shared table under a lock instead. Past
//! [`logweaver_marks::CALLSITES_MAX`] callsites, records of new sites are lost and counted ([`Counts::records_lost`]).
//!
//! [`MarksLogger::enabled`] answers from the level alone: whether any target is selected at that level.
//!
//! # Beside `tracing`
//!
//! A process has one `log` logger. Records of `log` take one of two routes, never both:
//!
//! - this crate: `log` records straight onto marks, the cheaper route;
//! - `tracing_log::LogTracer` as the logger, into `tracing` and its subscriber, `logweaver_tracing`'s: for an
//!   application that wants `log` records in its `tracing` layers too, such as `fmt`.
//!
//! `tracing`'s own events reach `log` only while no `tracing` subscriber is set (`tracing`'s `log` feature), or always
//! with its `log-always` feature. With `logweaver_tracing`'s subscriber set and `log-always` off, an event is
//! recorded once. `log-always` records each `tracing` event twice: once from `tracing`, once from `log`.

mod callsites;
mod values;

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering};

use exact_units::{Count, units};
use log::{LevelFilter, Log, Metadata, Record, SetLoggerError};
use logweaver_marks::Level;

static TEXT_CUT: AtomicU64 = AtomicU64::new(0);
static RECORDS_LOST: AtomicU64 = AtomicU64::new(0);
static FIELDS_LOST: AtomicU64 = AtomicU64::new(0);

#[cold]
pub(crate) fn count_text_cut() {
    TEXT_CUT.fetch_add(1, Ordering::Relaxed);
}

#[cold]
fn count_record_lost() {
    RECORDS_LOST.fetch_add(1, Ordering::Relaxed);
}

#[cold]
pub(crate) fn count_field_lost() {
    FIELDS_LOST.fetch_add(1, Ordering::Relaxed);
}

/// What the logger lost since the process started, beside what [`logweaver_marks::counts`] counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Messages and values cut at the most bytes [`logweaver_marks::Marker::text`] keeps.
    pub text_cut: Count<units::Item, u64>,
    /// Records not recorded, as their site came past [`logweaver_marks::CALLSITES_MAX`] callsites.
    pub records_lost: Count<units::Record, u64>,
    /// Key-values whose key their callsite has no field for.
    pub fields_lost: Count<units::Item, u64>,
}

/// What the logger lost since the process started.
pub fn counts() -> Counts {
    Counts {
        text_cut: read(&TEXT_CUT),
        records_lost: read(&RECORDS_LOST),
        fields_lost: read(&FIELDS_LOST),
    }
}

/// The count `counter` holds.
fn read<U>(counter: &AtomicU64) -> Count<U, u64> {
    Count::new(counter.load(Ordering::Relaxed))
}

/// Records `log`'s records as marks while the filter selects them ([`logweaver_marks::set_filter`]).
///
/// [`init`] installs it; a [`logweaver_marks::Drain`] takes what it recorded with the application's own marks.
///
/// An application with a logger of its own, such as one that also writes to a console, hands its records on to one.
#[derive(Clone, Copy, Debug)]
pub struct MarksLogger {
    /// The finest level whose records hold a long message.
    long_up_to: Level,
}

/// The logger [`init`] installs.
static LOGGER: MarksLogger = MarksLogger::new();

impl MarksLogger {
    /// The logger [`init`] installs: a warning and an error hold a long message, other records one of
    /// [`logweaver_marks::TEXT_MAX`] bytes.
    pub const fn new() -> Self {
        Self {
            long_up_to: Level::Warn,
        }
    }

    /// Records at `level` and above hold up to [`logweaver_marks::ARGS_WIDE_MAX`] bytes of message and key-values.
    ///
    /// Without it only warnings and errors do. A record that needs the room takes a lock and the heap, so give it a
    /// level of which there are few.
    #[must_use]
    pub const fn long_records(mut self, level: Level) -> Self {
        self.long_up_to = level;
        self
    }
}

impl Default for MarksLogger {
    fn default() -> Self {
        Self::new()
    }
}

/// Installs [`MarksLogger`] as the process's `log` logger, its maximum level following the marks' filter.
///
/// Adds a hook to the marks' filter ([`logweaver_marks::on_replace`]) that sets `log`'s maximum level after each
/// replace of the filter and each start and end of a boost.
///
/// # Errors
///
/// When the process has a `log` logger already.
///
/// # Panics
///
/// When [`logweaver_marks::HOOKS_MAX`] hooks are added already.
pub fn init() -> Result<(), SetLoggerError> {
    log::set_logger(&LOGGER)?;
    static HOOKED: Once = Once::new();
    HOOKED.call_once(|| logweaver_marks::on_replace(follow_filter));
    follow_filter();
    Ok(())
}

/// Sets `log`'s maximum level to the finest the marks' filter and its boosts select.
fn follow_filter() {
    log::set_max_level(level_filter(logweaver_marks::max_level_boosted()));
}

/// `log`'s level filter of a marks level; off for none.
const fn level_filter(level: Option<Level>) -> LevelFilter {
    match level {
        None => LevelFilter::Off,
        Some(Level::Error) => LevelFilter::Error,
        Some(Level::Warn) => LevelFilter::Warn,
        Some(Level::Info) => LevelFilter::Info,
        Some(Level::Debug) => LevelFilter::Debug,
        Some(Level::Trace) => LevelFilter::Trace,
    }
}

impl Log for MarksLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        logweaver_marks::max_level_boosted().is_some_and(|max| callsites::level(metadata.level()) <= max)
    }

    fn log(&self, record: &Record<'_>) {
        let Some(made) = callsites::of(record) else {
            count_record_lost();
            return;
        };
        let mut mark = logweaver_marks::instant(&made.callsite);
        if !mark.is_on() {
            return;
        }
        if callsites::level(record.level()) <= self.long_up_to {
            mark.long_args();
        }
        if !made.template && mark.text(0, *record.args()) {
            count_text_cut();
        }
        values::put(&mut mark, made, record.key_values());
    }

    /// Does nothing: a [`logweaver_marks::Drain`] takes the records.
    fn flush(&self) {}
}
