//! The cost limits of `logweaver_tracing`'s layer over a Registry (BENCH-1), the same as the subscriber's: a report
//! on stdout, and a failed run when one is missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench tracing_layer`. The stack is a Registry and `layer()` alone, the
//! marks' filter the stack's global filter, so the report shows what the layer form costs over the subscriber.
//! `layer_own_filter()` has no limits; `tracing_floor` shows it. What is measured, and how, is in `measure`.

#[path = "../tracing/measure.rs"]
mod measure;

use std::process::ExitCode;

use logweaver_benchmarks::report::render;
use logweaver_benchmarks::workload::Settings;
use logweaver_testkit::alloc::Counting;
use tracing_subscriber::layer::SubscriberExt;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let stack = tracing_subscriber::registry().with(logweaver_tracing::layer());
    let measured = tracing::subscriber::set_global_default(stack)
        .map_err(std::io::Error::other)
        .and_then(|()| measure::measure(&Settings::default(), "layer"));
    let (report, code) = render("logweaver_tracing layer cost limits (BENCH-1)", measured);
    print!("{report}");
    code
}
