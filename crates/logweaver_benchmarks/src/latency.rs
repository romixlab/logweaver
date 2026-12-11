//! Per-call times from timed batches, and their percentiles.

use std::fmt;
use std::hint::black_box;
use std::num::{NonZeroU32, NonZeroU128};
use std::time::Instant;

use exact_units::{Fixed, prefix, units};

/// A time in picoseconds: a call that takes less than a nanosecond still shows.
pub type Picos = Fixed<units::Second, prefix::Pico, u64>;

/// Picoseconds in a nanosecond.
const PICOS_PER_NANO: u64 = 1_000;

/// Times `batches` batches of `calls` calls of `call` and gives each batch's mean time of one call.
///
/// The clock is read once around a batch, so its own cost and resolution spread over `calls` calls.
pub fn sample(batches: NonZeroU32, calls: NonZeroU32, mut call: impl FnMut()) -> Vec<Picos> {
    let mut samples = Vec::new();
    for _ in 0..batches.get() {
        samples.push(per_call(calls, || {
            for _ in 0..calls.get() {
                call();
            }
        }));
    }
    samples
}

/// The mean time of one of the `calls` calls that `run` makes, timed together.
pub fn per_call(calls: NonZeroU32, run: impl FnOnce()) -> Picos {
    let start = Instant::now();
    run();
    let took = black_box(start.elapsed());
    let picos = took.as_nanos().saturating_mul(u128::from(PICOS_PER_NANO));
    let per_call = picos / NonZeroU128::from(calls);
    // A call past u64::MAX ps (213 days) shows as that.
    Picos::new(u64::try_from(per_call).unwrap_or(u64::MAX))
}

/// The median time of one read of the marks' clock, `logweaver_marks::now`, on this machine.
///
/// A span reads that clock twice, so its limit is checked net of two of these.
pub fn clock_read(batches: NonZeroU32, calls: NonZeroU32) -> Option<Picos> {
    Latency::of(sample(batches, calls, || {
        black_box(logweaver_marks::now());
    }))
    .map(|latency| latency.p50)
}

/// The time of one call at the median and the tail.
#[derive(Clone, Copy, Debug)]
pub struct Latency {
    /// Half of the batches were this fast or faster.
    pub p50: Picos,
    /// The 99th percentile.
    pub p99: Picos,
    /// The 99.9th percentile.
    pub p999: Picos,
}

impl Latency {
    /// The percentiles of `samples`; `None` when there are none.
    pub fn of(mut samples: Vec<Picos>) -> Option<Self> {
        samples.sort_unstable();
        let at = |per_mille: usize| {
            let last = samples.len().checked_sub(1)?;
            let index = last.checked_mul(per_mille)?.checked_div(1_000)?;
            samples.get(index).copied()
        };
        Some(Self {
            p50: at(500)?,
            p99: at(990)?,
            p999: at(999)?,
        })
    }
}

/// Shows a time in ns with two decimals.
pub struct Ns(pub Picos);

impl fmt::Display for Ns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let picos = self.0.get();
        let whole = picos / PICOS_PER_NANO;
        let hundredths = picos % PICOS_PER_NANO / 10;
        write!(f, "{whole}.{hundredths:02} ns")
    }
}
