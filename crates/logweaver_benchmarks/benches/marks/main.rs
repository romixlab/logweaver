//! The cost limits of `logweaver_marks` and of a record into the run (BENCH-1): a report on stdout, and a failed
//! run when one is missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench marks`. A verdict compares the median time of one call, the mean
//! of a timed batch, with its limit; p99 and p99.9 are over the batches. The numbers hold for the machine that ran
//! them only.

mod run;
mod workload;

use std::process::ExitCode;

use logweaver_testkit::alloc::Counting;

use exact_units::Bytes;
use logweaver_benchmarks::latency::Picos;
use logweaver_benchmarks::report::{Line, allocations, bytes_per_record, missing, render, spans, timed};

use logweaver_benchmarks::workload::{self as shared, Settings};

use crate::workload::Written;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A mark with marking off.
const MARK_OFF_MAX: Picos = Picos::new(2_000);
/// A span with marking on, on one thread.
const SPAN_ON_MAX: Picos = Picos::new(100_000);
/// A span with marking on, on several threads at once.
const SPAN_ON_THREADS_MAX: Picos = Picos::new(150_000);
/// The writer's time of a record into the run, on the drain's thread.
const INTO_RUN_MAX: Picos = Picos::new(200_000);
/// The bytes a run holds for a record, sealed.
const RECORD_HELD_MAX: Bytes<u64> = Bytes::new(16);

fn measure(settings: &Settings) -> std::io::Result<Vec<Line>> {
    let mut lines = Vec::new();
    for (what, written) in [("mark off", Written::ByHand), ("span! off", Written::ByMacro)] {
        let what = what.to_owned();
        lines.push(match workload::off(settings, written) {
            Some(latency) => timed(what, latency, MARK_OFF_MAX),
            None => missing(what),
        });
    }
    let one = std::num::NonZeroU32::MIN;
    for (written, threads, limit) in [
        (Written::ByHand, one, SPAN_ON_MAX),
        (Written::ByHand, settings.threads, SPAN_ON_THREADS_MAX),
        (Written::ByMacro, one, SPAN_ON_MAX),
    ] {
        let what = format!(
            "{} on, {threads} thread{}",
            if written == Written::ByHand { "span" } else { "span!" },
            if threads == one { "" } else { "s at once" }
        );
        match shared::on(settings, threads, || written.mark())? {
            Some(measured) => lines.extend(spans(&what, measured, limit)),
            None => lines.push(missing(what)),
        }
    }
    let what = "a record into the run, 3 depths";
    match run::into_run(settings)? {
        Some(measured) => {
            lines.extend(spans(what, measured.spans, INTO_RUN_MAX));
            lines.push(bytes_per_record(
                format!("{what}: bytes held"),
                measured.held,
                measured.timed,
                RECORD_HELD_MAX,
            ));
        }
        None => lines.push(missing(what.to_owned())),
    }
    let what = format!("allocations of {} warm frames and drains", settings.frames);
    lines.push(allocations(what, shared::warm_frames(settings, workload::frame)));
    Ok(lines)
}

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let (report, code) = render("logweaver_marks cost limits (BENCH-1)", measure(&Settings::default()));
    print!("{report}");
    code
}
