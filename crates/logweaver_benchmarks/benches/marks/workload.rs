//! What is measured: marks with marking off, spans with marking on, and a warm frame.

use logweaver_marks::{ArgKind, Callsite, Field, Filter, instant, set_filter, span};

use logweaver_benchmarks::latency::{self, Latency};
use logweaver_benchmarks::workload::Settings;

static SPAN: Callsite = Callsite::span("bench.span");
static FRAME: Callsite = Callsite::span("bench.frame").with_fields(&[Field::new("n", ArgKind::U64)]);
static PIXEL: Callsite = Callsite::instant("bench.pixel").with_fields(&[Field::new("name", ArgKind::Str)]);

/// How a measured span is written: with a callsite static and `span()`, or with `span!`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Written {
    /// A `static` callsite and [`span`](fn@span): [`one_span`].
    ByHand,
    /// The `span!` macro with a field: [`one_macro_span`].
    ByMacro,
}

impl Written {
    /// One span written this way.
    #[inline(always)]
    pub fn mark(self) {
        match self {
            Self::ByHand => one_span(),
            Self::ByMacro => one_macro_span(),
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

/// A frame: a span with an argument and ten instants with text.
pub fn frame(n: u64) {
    let mut frame = span(&FRAME);
    frame.u64(0, n);
    for _ in 0..10 {
        instant(&PIXEL).str(0, "lit");
    }
}
