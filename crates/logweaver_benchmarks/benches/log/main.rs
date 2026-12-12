//! The cost of `log::info!` through `logweaver_log` (BENCH-1), next to the marks' `info!` and `tracing`'s `info!`
//! through `logweaver_tracing`'s subscriber, measured in one run: a report on stdout, and a failed run when a limit is
//! missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench log`. Each call writes Quill's message, `"Logging str: {}, int: {},
//! double: {}"`, with a string, an integer and a double:
//!
//! - the marks' `info!` encodes the three values and formats nothing;
//! - `tracing`'s `info!` with the message's arguments formats the message, as `log`'s does;
//! - `log::info!` with the message's arguments formats the message into the record's `message` field;
//! - `log::info!` with the three values as key-values, its message static, encodes them and formats nothing.
//!
//! The four take the same machine at the same moment, so the run compares them even while other builds load it. A
//! verdict compares the median time of one call, the mean of a timed batch, with its limit; p99 and p99.9 are over
//! the batches. The numbers hold for the machine that ran them only.

use std::hint::black_box;
use std::num::NonZeroU32;
use std::process::ExitCode;

use logweaver_benchmarks::latency::{self, Latency, Picos};
use logweaver_benchmarks::report::{Line, allocations, missing, render, spans, timed};
use logweaver_benchmarks::workload::{Settings, on, warm_frames};
use logweaver_marks::{Filter, set_filter};
use logweaver_testkit::alloc::Counting;
use logweaver_tracing::MarksSubscriber;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A call with marking off.
const CALL_OFF_MAX: Picos = Picos::new(2_000);
/// A call that encodes its values with marking on, on one thread.
const ENCODED_ON_MAX: Picos = Picos::new(100_000);
/// A call that encodes its values with marking on, on several threads at once.
const ENCODED_ON_THREADS_MAX: Picos = Picos::new(150_000);
/// `log::info!` with key-values with marking on, on one thread: `log`'s record, its calls through `dyn` and the lookup
/// of its callsite come on top of the encoding.
const LOG_KV_ON_MAX: Picos = Picos::new(150_000);
/// `log::info!` with key-values with marking on, on several threads at once.
const LOG_KV_ON_THREADS_MAX: Picos = Picos::new(200_000);
/// A call that formats its message with marking on, on one thread: a double's formatting comes on top.
const FORMATTED_ON_MAX: Picos = Picos::new(250_000);
/// A call that formats its message with marking on, on several threads at once.
const FORMATTED_ON_THREADS_MAX: Picos = Picos::new(300_000);

/// Records one call makes.
const RECORDS_A_CALL: NonZeroU32 = NonZeroU32::MIN;

/// Quill's message through the marks' `info!`: the values are encoded, never formatted.
#[inline(always)]
fn marks_info() {
    logweaver_marks::info!(
        name: "bench.info",
        "Logging str: {s}, int: {i}, double: {d}",
        s: str = black_box("Lorem ipsum dolor sit amet"),
        i: u64 = black_box(1_234_567_u64),
        d: f64 = black_box(1.234_567_8)
    );
}

/// Quill's message through `tracing`'s `info!`, formatted.
#[inline(always)]
fn tracing_info() {
    tracing::info!(
        "Logging str: {}, int: {}, double: {}",
        black_box("Lorem ipsum dolor sit amet"),
        black_box(1_234_567_u64),
        black_box(1.234_567_8)
    );
}

/// Quill's message through `log::info!`, formatted.
#[inline(always)]
fn log_info() {
    log::info!(
        "Logging str: {}, int: {}, double: {}",
        black_box("Lorem ipsum dolor sit amet"),
        black_box(1_234_567_u64),
        black_box(1.234_567_8)
    );
}

/// Quill's values through `log::info!` as key-values, its message static: encoded, never formatted.
#[inline(always)]
fn log_info_kv() {
    log::info!(
        s = black_box("Lorem ipsum dolor sit amet"),
        i = black_box(1_234_567_u64),
        d = black_box(1.234_567_8);
        "Logging str, int and double"
    );
}

/// A call measured: its name, the call, and its limits on one thread and on several.
#[derive(Clone, Copy)]
struct Call {
    name: &'static str,
    call: fn(),
    on_max: Picos,
    on_threads_max: Picos,
}

/// The calls measured.
const CALLS: [Call; 4] = [
    Call {
        name: "info!",
        call: marks_info,
        on_max: ENCODED_ON_MAX,
        on_threads_max: ENCODED_ON_THREADS_MAX,
    },
    Call {
        name: "tracing::info!, subscriber",
        call: tracing_info,
        on_max: FORMATTED_ON_MAX,
        on_threads_max: FORMATTED_ON_THREADS_MAX,
    },
    Call {
        name: "log::info!",
        call: log_info,
        on_max: FORMATTED_ON_MAX,
        on_threads_max: FORMATTED_ON_THREADS_MAX,
    },
    Call {
        name: "log::info! key-values",
        call: log_info_kv,
        on_max: LOG_KV_ON_MAX,
        on_threads_max: LOG_KV_ON_THREADS_MAX,
    },
];

/// One call of `call` with marking off: the level check of its macro and nothing else.
fn off(settings: &Settings, call: fn()) -> Option<Latency> {
    set_filter(Filter::OFF);
    Latency::of(latency::sample(settings.batches, settings.calls_off, call))
}

/// A frame: ten `log` calls with a formatted message and ten with key-values.
fn frame(n: u64) {
    for _ in 0..10 {
        log::info!("frame {n}, lane {}", black_box(3_u64));
        log::info!(n, lit = true; "frame");
    }
}

fn measure(settings: &Settings) -> std::io::Result<Vec<Line>> {
    let mut lines = Vec::new();
    for Call { name, call, .. } in CALLS {
        let what = format!("{name} off");
        lines.push(match off(settings, call) {
            Some(latency) => timed(what, latency, CALL_OFF_MAX),
            None => missing(what),
        });
    }
    let one = NonZeroU32::MIN;
    for threads in [one, settings.threads] {
        for Call {
            name,
            call,
            on_max,
            on_threads_max,
        } in CALLS
        {
            let (what, limit) = if threads == one {
                (format!("{name} on, 1 thread"), on_max)
            } else {
                (format!("{name} on, {threads} threads at once"), on_threads_max)
            };
            match on(settings, threads, RECORDS_A_CALL, call)? {
                Some(measured) => lines.extend(spans(&what, measured, limit)),
                None => lines.push(missing(what)),
            }
        }
    }
    let what = format!("allocations of {} warm frames of log calls and drains", settings.frames);
    lines.push(allocations(what, warm_frames(settings, frame)));
    Ok(lines)
}

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let installed = tracing::subscriber::set_global_default(MarksSubscriber::new())
        .map_err(std::io::Error::other)
        .and_then(|()| logweaver_log::init().map_err(|e| std::io::Error::other(e.to_string())));
    let measured = installed.and_then(|()| measure(&Settings::default()));
    let (report, code) = render("logweaver_log cost next to info! and tracing (BENCH-1)", measured);
    print!("{report}");
    code
}
