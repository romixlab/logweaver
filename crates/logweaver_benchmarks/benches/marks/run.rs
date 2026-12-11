//! A record into the run: the writer's time a record on the drain's thread, and the bytes the run holds for it.

use std::io;
use std::num::NonZeroU32;
use std::thread;

use eventfull_store::MemoryBound;
use exact_units::{Bytes, Count, units};
use logweaver::Writer;
use logweaver_marks::{Callsite, Drain, Filter, Level, counts, set_filter, set_target_budget, set_thread_buffer, span};
use logweaver_testkit::run::{memory_run, options};

use logweaver_benchmarks::latency::{self, Latency};
use logweaver_benchmarks::report::Spans;
use logweaver_benchmarks::tally::{Drains, Tally};
use logweaver_benchmarks::workload::Settings;

static OUTER: Callsite = Callsite::span("bench.outer");
static MIDDLE: Callsite = Callsite::span("bench.middle");
static INNER: Callsite = Callsite::span("bench.inner");

/// Records one call of [`three_deep`] makes.
const RECORDS_A_CALL: NonZeroU32 = NonZeroU32::new(3).expect("three spans");

/// What the writer took for the records of a run and what the run holds.
pub struct IntoRun {
    /// The writer's time of one record, a drain's mean, and the records lost.
    pub spans: Spans,
    /// The bytes the run grew by in the timed batches, sealed.
    pub held: Bytes<u64>,
    /// The records of the timed batches.
    pub timed: Count<units::Record, u64>,
}

/// Three spans, one in the other, at depths 0, 1 and 2.
fn three_deep() {
    let _outer = span(&OUTER);
    let _middle = span(&MIDDLE);
    let _inner = span(&INNER);
}

/// Drains batches of records into a writer on a run in memory and times each drain.
///
/// Runs on a thread of its own, which makes the records and drains them, so a drain hands only its records. The
/// writer seals every second, as by default; seals fall in the batches that reach one, the tail.
pub fn into_run(settings: &Settings) -> io::Result<Option<IntoRun>> {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(None);
    set_thread_buffer(settings.thread_buffer);
    let settings = *settings;
    let measured = thread::spawn(move || measure(&settings))
        .join()
        .map_err(|_panic| io::Error::other("the writer's measurement panicked"))?;
    // The ended thread's buffer is let go at the next drain: this one, not one of a later measurement.
    Drain::new().drain(&mut Tally::default());
    measured
}

fn measure(settings: &Settings) -> io::Result<Option<IntoRun>> {
    let bound = MemoryBound {
        bytes_max: settings.run_max.get(),
    };
    let run = memory_run(bound, logweaver::run_options(options())).map_err(io::Error::other)?;
    let mut writer = Writer::new(run, logweaver::Settings::default()).map_err(io::Error::other)?;
    let records = settings
        .calls_on
        .checked_mul(RECORDS_A_CALL)
        .ok_or_else(|| io::Error::other("too many records"))?;
    let dropped_before = counts().dropped;
    let mut drain = Drain::new();
    let batch = || (0..settings.calls_on.get()).for_each(|_| three_deep());
    batch();
    drain.drain(&mut writer);
    let held_before = held(&writer)?;
    let mut samples = Vec::new();
    for _ in 0..settings.batches.get() {
        batch();
        samples.push(latency::per_call(records, || drain.drain(&mut writer)));
    }
    writer.seal().map_err(io::Error::other)?;
    let timed = u64::from(settings.batches.get()).saturating_mul(u64::from(records.get()));
    let made = u64::from(settings.batches.get())
        .saturating_add(1)
        .saturating_mul(u64::from(records.get()));
    let held = Bytes::new(held(&writer)?.get().saturating_sub(held_before.get()));
    Ok(Latency::of(samples).map(|latency| IntoRun {
        spans: Spans {
            latency,
            made: Count::new(made),
            handed: Count::new(made.saturating_sub(writer.lost().get())),
            dropped: Count::new(counts().dropped.get().saturating_sub(dropped_before.get())),
            drains: Drains::default(),
            buffer: None,
        },
        held,
        timed: Count::new(timed),
    }))
}

/// The bytes the memory project of `writer`'s run holds.
fn held(writer: &Writer) -> io::Result<Bytes<u64>> {
    let held = writer
        .run()
        .memory_held()
        .ok_or_else(|| io::Error::other("the run is not in memory"))?;
    Ok(Bytes::new(held.map_err(io::Error::other)?.bytes))
}
