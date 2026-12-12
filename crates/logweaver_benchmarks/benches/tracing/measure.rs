//! What the benches of `logweaver_tracing` measure, the subscriber's and the layer's alike, under the same limits.
//!
//! A span is `info_span!` entered and dropped: made, entered, left and closed. A verdict compares the median time of
//! one span, the mean of a timed batch, with its limit; p99 and p99.9 are over the batches. The numbers hold for the
//! machine that ran them only.

use std::hint::black_box;
use std::num::NonZeroU32;

use logweaver_benchmarks::latency::{self, Latency, Picos};
use logweaver_benchmarks::report::{Line, allocations, frame_share, missing, records_lost, spans_net, timed};
use logweaver_benchmarks::workload::{Settings, on, warm_frames};
use logweaver_marks::{Filter, Level, set_filter};
/// A span with marking off.
const SPAN_OFF_MAX: Picos = Picos::new(2_000);
/// A span with marking on, on one thread.
const SPAN_ON_MAX: Picos = Picos::new(100_000);
/// A span with marking on, on several threads at once.
const SPAN_ON_THREADS_MAX: Picos = Picos::new(150_000);

/// A frame at 60 Hz: 1/60 s.
const FRAME_PERIOD: Picos = Picos::new(16_666_667_000);
/// What a frame's marks may take: 1% of the frame.
const FRAME_MARKS_MAX: Picos = Picos::new(166_666_670);

/// Records one span makes.
const RECORDS_A_SPAN: NonZeroU32 = NonZeroU32::MIN;
/// Records one [`frame`] makes: its span and ten events.
const RECORDS_A_FRAME: NonZeroU32 = NonZeroU32::new(11).expect("a span and ten events");

/// One span as a library writes it: made, entered, left at the end of its scope and closed.
#[inline(always)]
fn one_span() {
    let _span = tracing::info_span!("bench.span").entered();
}

/// A frame: a span with a value and ten events with text.
fn frame(n: u64) {
    let _frame = tracing::info_span!("bench.frame", n).entered();
    for _ in 0..10 {
        tracing::info!(name = "lit");
    }
}

/// One call of `call` with marking off: `tracing`'s level check and nothing else.
fn off(settings: &Settings, call: fn()) -> Option<Latency> {
    set_filter(Filter::OFF);
    Latency::of(latency::sample(settings.batches, settings.calls_off, call))
}

/// The lines of the dispatcher installed as the process's default, `form` naming it in each line.
pub fn measure(settings: &Settings, form: &str) -> std::io::Result<Vec<Line>> {
    let calls: [(&str, fn()); 1] = [("info_span!", one_span)];
    let mut lines = Vec::new();
    for (name, call) in calls {
        let what = format!("{name} off, {form}");
        lines.push(match off(settings, call) {
            Some(latency) => timed(what, latency, SPAN_OFF_MAX),
            None => missing(what),
        });
    }
    set_filter(Filter::up_to(Level::Trace));
    let clock = latency::clock_read(settings.batches, settings.calls_off);
    for (name, call) in calls {
        for (threads, limit) in [(NonZeroU32::MIN, SPAN_ON_MAX), (settings.threads, SPAN_ON_THREADS_MAX)] {
            let what = if threads == NonZeroU32::MIN {
                format!("{name} on, {form}, 1 thread")
            } else {
                format!("{name} on, {form}, {threads} threads at once")
            };
            match on(settings, threads, RECORDS_A_SPAN, call)? {
                Some(measured) => lines.extend(spans_net(&what, measured, limit, clock)),
                None => lines.push(missing(what)),
            }
        }
    }
    let what = format!("frame: a span and 10 events, {form} on");
    match on(settings, NonZeroU32::MIN, RECORDS_A_FRAME, || frame(black_box(7)))? {
        Some(measured) => {
            lines.push(frame_share(&what, measured.latency, FRAME_PERIOD, FRAME_MARKS_MAX));
            lines.push(records_lost(&what, &measured));
        }
        None => lines.push(missing(what)),
    }
    let what = format!("allocations of {} warm frames and drains, {form}", settings.frames);
    lines.push(allocations(what, warm_frames(settings, frame)));
    Ok(lines)
}
