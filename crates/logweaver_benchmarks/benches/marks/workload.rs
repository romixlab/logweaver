//! What is measured: marks with marking off, spans with marking on, and a warm frame.

use std::hint::black_box;
use std::num::NonZeroU32;
use std::sync::Barrier;
use std::thread;

use exact_units::{Bytes, Count, Millis, Nanos, units};
use logweaver_marks::{
    ArgKind, Callsite, CallsiteId, Drain, Draining, Field, Level, Records, Sink, ThreadInfo, counts, instant,
    set_level, set_thread_buffer, span,
};
use logweaver_testkit::alloc::allocations;

use crate::latency::{self, Latency, Picos};

static SPAN: Callsite = Callsite::span("bench.span");
static FRAME: Callsite = Callsite::span("bench.frame").with_fields(&[Field::new("n", ArgKind::U64)]);
static PIXEL: Callsite = Callsite::instant("bench.pixel").with_fields(&[Field::new("name", ArgKind::Str)]);

/// How much is measured, and how marks are drained meanwhile.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// Timed batches per thread.
    pub batches: NonZeroU32,
    /// Marks with marking off in one batch: enough that a batch spans many ticks of a coarse clock.
    pub calls_off: NonZeroU32,
    /// Spans with marking on in one batch.
    pub calls_on: NonZeroU32,
    /// Threads that mark at once in the measurement of several threads.
    pub threads: NonZeroU32,
    /// How often a drain thread empties the buffers while spans are measured.
    pub drain_every: Millis<u64>,
    /// The buffer of each thread while spans are measured: large enough that nothing is dropped between drains.
    pub thread_buffer: Bytes<u32>,
    /// Warm frames whose allocations are counted.
    pub frames: NonZeroU32,
}

/// `n`, checked at compile time when called in a constant.
#[expect(clippy::panic, reason = "called in const blocks only, where a zero fails the build")]
const fn nonzero(n: u32) -> NonZeroU32 {
    match NonZeroU32::new(n) {
        Some(n) => n,
        None => panic!("a count of the settings is zero"),
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            batches: const { nonzero(2_000) },
            calls_off: const { nonzero(10_000) },
            calls_on: const { nonzero(1_000) },
            threads: const { nonzero(4) },
            drain_every: Millis::new(1),
            thread_buffer: Bytes::new(16 << 20),
            frames: const { nonzero(1_000) },
        }
    }
}

/// Spans measured with marking on, and what became of their records.
#[derive(Clone, Copy, Debug)]
pub struct Spans {
    /// The time of one span.
    pub latency: Latency,
    /// Spans made, the untimed first batch of each thread included.
    pub made: Count<units::Record, u64>,
    /// Records the drain thread handed on.
    pub handed: Count<units::Record, u64>,
    /// Records dropped on a full buffer while measuring.
    pub dropped: Count<units::Record, u64>,
}

/// Counts the records it is handed, allocating nothing.
#[derive(Default)]
struct Tally {
    records: u64,
}

impl Sink for Tally {
    fn callsite(&mut self, _id: CallsiteId, _callsite: &'static Callsite) {}

    fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
        let handed = u64::try_from(records.count()).unwrap_or(u64::MAX);
        self.records = self.records.saturating_add(handed);
    }

    fn gauge(&mut self, _at: Nanos<u64>, _name: &'static str, _value: i64) {}
}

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
    fn mark(self) {
        match self {
            Self::ByHand => one_span(),
            Self::ByMacro => one_macro_span(),
        }
    }
}

/// One span with marking off: a level check and nothing else.
pub fn off(settings: &Settings, written: Written) -> Option<Latency> {
    set_level(None);
    let samples = latency::sample(settings.batches, settings.calls_off, || written.mark());
    Latency::of(samples)
}

/// One span with marking on, on `threads` threads at once, while a drain thread empties their buffers.
///
/// Each thread runs one untimed batch first, so its buffer and the callsite exist before timing starts.
pub fn on(settings: &Settings, threads: NonZeroU32, written: Written) -> std::io::Result<Option<Spans>> {
    set_level(Some(Level::Trace));
    set_thread_buffer(settings.thread_buffer);
    let dropped_before = counts().dropped;
    let draining = Draining::start(Tally::default(), settings.drain_every)?;
    let start = Barrier::new(usize::try_from(threads.get()).unwrap_or(usize::MAX));
    let samples: Vec<Picos> = thread::scope(|scope| {
        let marking: Vec<_> = (0..threads.get())
            .map(|_| {
                scope.spawn(|| {
                    for _ in 0..settings.calls_on.get() {
                        written.mark();
                    }
                    start.wait();
                    latency::sample(settings.batches, settings.calls_on, || written.mark())
                })
            })
            .collect();
        marking.into_iter().filter_map(|t| t.join().ok()).flatten().collect()
    });
    let tally = draining
        .stop()
        .map_err(|_panic| std::io::Error::other("the drain thread panicked"))?;
    let per_thread = u64::from(settings.batches.get())
        .saturating_add(1)
        .saturating_mul(u64::from(settings.calls_on.get()));
    Ok(Latency::of(samples).map(|latency| Spans {
        latency,
        made: Count::new(per_thread.saturating_mul(u64::from(threads.get()))),
        handed: Count::new(tally.records),
        dropped: Count::new(counts().dropped.get().saturating_sub(dropped_before.get())),
    }))
}

/// One span as code marks it: of a static callsite, the guard dropped at the end of its scope.
///
/// Nothing hides the callsite or the guard from the compiler, as in an application: the level of `SPAN` folds into
/// the code, and the relaxed load of the level set stays in every call.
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
fn frame(n: u64) {
    let mut frame = span(&FRAME);
    frame.u64(0, n);
    for _ in 0..10 {
        instant(&PIXEL).str(0, "lit");
    }
}

/// Allocations of warm frames, each drained on its own thread; `None` when allocations are not counted.
///
/// Runs on a thread of its own with the default buffer, whose allocations only this measurement makes.
pub fn warm_frames(settings: &Settings) -> Option<Count<units::Item, u64>> {
    set_level(Some(Level::Trace));
    set_thread_buffer(logweaver_marks::THREAD_BUFFER_DEFAULT);
    let frames = settings.frames;
    thread::spawn(move || {
        let mut drain = Drain::new();
        let mut tally = Tally::default();
        frame(0);
        drain.drain(&mut tally);
        let before = allocations();
        for n in 1..=frames.get() {
            frame(u64::from(n));
            drain.drain(&mut tally);
        }
        let after = allocations();
        drop(black_box(Vec::<u8>::with_capacity(1)));
        let counting = allocations() > after;
        counting.then(|| Count::new(after.get().saturating_sub(before.get())))
    })
    .join()
    .ok()
    .flatten()
}
