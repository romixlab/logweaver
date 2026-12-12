//! What every bench measures the same way: spans on several threads at once, and warm frames.

use std::hint::black_box;
use std::num::NonZeroU32;
use std::sync::Barrier;
use std::thread;
use std::time::Instant;

use exact_units::{Bytes, Count, Millis, Nanos, units};
use logweaver_marks::{Drain, Draining, Filter, Level, counts, set_filter, set_target_budget, set_thread_buffer};
use logweaver_testkit::alloc::allocations;

use crate::latency::{self, Latency, Picos};
use crate::report::Spans;
use crate::tally::{Buffer, Tally};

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
    /// The buffer of each thread while spans are measured: it holds tens of ms of the fastest workload, so a drain
    /// that keeps its period drops nothing. A drain away longer, on a loaded host, drops and counts what does not fit.
    pub thread_buffer: Bytes<u32>,
    /// Warm frames whose allocations are counted.
    pub frames: NonZeroU32,
    /// Bytes the memory run of the writer's measurement may hold: more than it is written, so it drops nothing.
    pub run_max: Bytes<u64>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            batches: const { NonZeroU32::new(2_000).expect("a count of the settings is not zero") },
            calls_off: const { NonZeroU32::new(10_000).expect("a count of the settings is not zero") },
            calls_on: const { NonZeroU32::new(1_000).expect("a count of the settings is not zero") },
            threads: const { NonZeroU32::new(4).expect("a count of the settings is not zero") },
            drain_every: Millis::new(1),
            thread_buffer: Bytes::new(16 << 20),
            frames: const { NonZeroU32::new(1_000).expect("a count of the settings is not zero") },
            run_max: Bytes::new(1 << 30),
        }
    }
}

/// Calls of `mark` with marking on, each making `records_a_call` records, on `threads` threads at once, while a
/// drain thread empties their buffers.
///
/// A buffer is filled with no drain first ([`fill`]), so that the report tells a drop on a full buffer from a loss.
/// Each thread runs one untimed batch, so its buffer and the callsite exist before timing starts.
pub fn on(
    settings: &Settings,
    threads: NonZeroU32,
    records_a_call: NonZeroU32,
    mark: impl Fn() + Sync,
) -> std::io::Result<Option<Spans>> {
    let buffer = fill(settings, records_a_call, &mark)?;
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(None);
    set_thread_buffer(settings.thread_buffer);
    let dropped_before = counts().dropped;
    let draining = Draining::start(Tally::default(), settings.drain_every)?;
    let samples = sampled(settings, threads, &mark);
    let tally = draining
        .stop()
        .map_err(|_panic| std::io::Error::other("the drain thread panicked"))?;
    let made = u64::from(settings.batches.get())
        .saturating_add(1)
        .saturating_mul(u64::from(settings.calls_on.get()))
        .saturating_mul(u64::from(threads.get()))
        .saturating_mul(u64::from(records_a_call.get()));
    Ok(Latency::of(samples).map(|latency| Spans {
        latency,
        made: Count::new(made),
        handed: Count::new(tally.records),
        dropped: Count::new(counts().dropped.get().saturating_sub(dropped_before.get())),
        drains: tally.drains,
        buffer,
    }))
}

/// The time of each timed batch of [`Settings::calls_on`] calls of `call`, on `threads` threads at once.
///
/// Each thread runs one untimed batch first; the threads start timing together.
pub fn sampled(settings: &Settings, threads: NonZeroU32, call: impl Fn() + Sync) -> Vec<Picos> {
    let start = Barrier::new(usize::try_from(threads.get()).unwrap_or(usize::MAX));
    thread::scope(|scope| {
        let calling: Vec<_> = (0..threads.get())
            .map(|_| {
                scope.spawn(|| {
                    for _ in 0..settings.calls_on.get() {
                        call();
                    }
                    start.wait();
                    latency::sample(settings.batches, settings.calls_on, &call)
                })
            })
            .collect();
        calling.into_iter().filter_map(|t| t.join().ok()).flatten().collect()
    })
}

/// Fills a buffer of [`Settings::thread_buffer`] bytes with calls of `mark`, each making `records_a_call` records,
/// on a thread of its own with no drain, until a record does not fit.
///
/// `None` when nothing was dropped within as many calls as the buffer has bytes: then `mark` records nothing.
pub fn fill(
    settings: &Settings,
    records_a_call: NonZeroU32,
    mark: impl Fn() + Sync,
) -> std::io::Result<Option<Buffer>> {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(None);
    set_thread_buffer(settings.thread_buffer);
    let calls_max = settings.thread_buffer.get();
    let filled = thread::scope(|scope| {
        scope
            .spawn(|| {
                let dropped_before = counts().dropped;
                let start = Instant::now();
                (0..calls_max).find_map(|_| {
                    mark();
                    (counts().dropped != dropped_before).then(|| start.elapsed())
                })
            })
            .join()
    })
    .map_err(|_panic| std::io::Error::other("the fill of a buffer panicked"))?;
    // The ended thread's records go now, so that no later measurement is handed them.
    let mut tally = Tally::default();
    Drain::new().drain(&mut tally);
    Ok(filled.zip(tally.drains.full).map(|(took, full)| Buffer {
        full_min: Count::new(full.held_min.get().saturating_sub(u64::from(records_a_call.get()))),
        fills_in: Nanos::try_from(took).unwrap_or(Nanos::new(u64::MAX)),
    }))
}

/// Allocations of warm frames made by `frame`, each drained on its own thread; `None` when allocations are not
/// counted.
///
/// Runs on a thread of its own with the default buffer, whose allocations only this measurement makes.
pub fn warm_frames(settings: &Settings, frame: fn(u64)) -> Option<Count<units::Item, u64>> {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(None);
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
