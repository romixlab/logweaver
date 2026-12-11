//! The cost limits of `logweaver_marks` (BENCH-1): a report on stdout, and a failed run when one is missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench marks`. A verdict compares the median time of one call, the mean
//! of a timed batch, with its limit; p99 and p99.9 are over the batches. The numbers hold for the machine that ran
//! them only.

mod workload;

use std::process::ExitCode;

use logweaver_testkit::alloc::Counting;

use logweaver_benchmarks::latency::Picos;
use logweaver_benchmarks::report::{Line, allocations, missing, spans, timed};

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
    let what = format!("allocations of {} warm frames and drains", settings.frames);
    lines.push(allocations(what, shared::warm_frames(settings, workload::frame)));
    Ok(lines)
}

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn print(lines: &[Line]) {
    let width = lines.iter().map(|l| l.what.len()).max().unwrap_or(0);
    println!("logweaver_marks cost limits (BENCH-1)");
    for line in lines {
        let verdict = if line.kept { "kept" } else { "MISSED" };
        println!(
            "  {:width$}  {:44}  limit {:>9}  {verdict}",
            line.what, line.measured, line.limit
        );
    }
}

fn main() -> ExitCode {
    let settings = Settings::default();
    match measure(&settings) {
        Ok(lines) => {
            print(&lines);
            if lines.iter().all(|l| l.kept) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => {
            print(&[Line {
                what: "the bench".to_owned(),
                measured: error.to_string(),
                limit: String::new(),
                kept: false,
            }]);
            ExitCode::FAILURE
        }
    }
}
