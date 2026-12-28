//! What is measured: marks with marking off, spans with marking on, and a warm frame.

use std::hint::black_box;
use std::num::NonZeroU32;

use logweaver_marks::{ArgKind, Callsite, Field, Filter, instant, set_filter, since, span};

use logweaver_benchmarks::latency::{self, Latency};
use logweaver_benchmarks::workload::Settings;

static SPAN: Callsite = Callsite::span("bench.span");
static WAIT: Callsite = Callsite::span("bench.wait").with_fields(&[Field::new("n", ArgKind::U64)]);
static FRAME: Callsite = Callsite::span("bench.frame").with_fields(&[Field::new("n", ArgKind::U64)]);
static PIXEL: Callsite = Callsite::instant("bench.pixel").with_fields(&[Field::new("name", ArgKind::Str)]);

/// Records one measured mark makes: a span or an `info!`.
pub const RECORDS_A_SPAN: NonZeroU32 = NonZeroU32::MIN;
/// Records one [`frame`] makes: its span and ten instants.
pub const RECORDS_A_FRAME: NonZeroU32 = NonZeroU32::new(11).expect("a span and ten instants");

/// How a measured mark is written: with a callsite static and `span()`, with `span!`, or Quill's message with `info!`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Written {
    /// A `static` callsite and [`span`](fn@span): [`one_span`].
    Hand,
    /// The `span!` macro with a field: [`one_macro_span`].
    Macro,
    /// The `span!` macro ended with `end_span!`, which sets its field: [`one_ended_span`].
    Ended,
    /// The `async_span!` macro ended with `end_span!`, which sets its field: [`one_async_span`].
    Async,
    /// A stretch begun with [`since`] and recorded at its end with a field: [`one_since`].
    Since,
    /// Quill's logger benchmark message through `info!`: a string, an integer and a double: [`one_info`].
    Info,
}

impl Written {
    /// One span written this way.
    #[inline(always)]
    pub fn mark(self) {
        match self {
            Self::Hand => one_span(),
            Self::Macro => one_macro_span(),
            Self::Ended => one_ended_span(),
            Self::Async => one_async_span(),
            Self::Since => one_since(),
            Self::Info => one_info(),
        }
    }
}

/// One span with marking off: the check of its callsite's cached decision and nothing else.
pub fn off(settings: &Settings, written: Written) -> Option<Latency> {
    set_filter(Filter::OFF);
    let samples = latency::sample(settings.batches, settings.calls_off, || written.mark());
    Latency::of(samples)
}

/// One span as code marks it: of a static callsite, the guard dropped at the end of its scope.
///
/// Nothing hides the callsite or the guard from the compiler, as in an application: the relaxed load of `SPAN`'s
/// decision stays in every call.
#[inline(always)]
fn one_span() {
    let _guard = span(&SPAN);
}

/// One span as the `span!` macro writes it, with a field whose value is evaluated only while marks are on.
#[inline(always)]
fn one_macro_span() {
    let _guard = logweaver_marks::span!("bench.macro_span", n: u64 = 7);
}

/// A thread span as `span!` and `end_span!` write it: opened, then ended with a field found by its name.
#[inline(always)]
fn one_ended_span() {
    let span = logweaver_marks::span!("bench.ended_span", n: u64 = _);
    logweaver_marks::end_span!(span, n: u64 = 7);
}

/// The least an async span does: opened, then ended with a field.
#[inline(always)]
fn one_async_span() {
    let span = logweaver_marks::async_span!("bench.async_span", n: u64 = _);
    logweaver_marks::end_span!(span, n: u64 = 7);
}

/// A stretch as a wait for a lock marks it: its start taken, then recorded as a span with a field.
#[inline(always)]
fn one_since() {
    since(&WAIT).end(|wait| {
        wait.u64(0, 7);
    });
}

/// Quill's message, `"Logging str: {}, int: {}, double: {}"`, as `info!` writes it: the values are encoded, never
/// formatted.
#[inline(always)]
fn one_info() {
    logweaver_marks::info!(
        name: "bench.info",
        "Logging str: {s}, int: {i}, double: {d}",
        s: str = black_box("Lorem ipsum dolor sit amet"),
        i: u64 = black_box(1_234_567_u64),
        d: f64 = black_box(1.234_567_8)
    );
}

/// A frame: a span with an argument and ten instants with text.
pub fn frame(n: u64) {
    let mut frame = span(&FRAME);
    frame.u64(0, n);
    for _ in 0..10 {
        instant(&PIXEL).str(0, "lit");
    }
}
