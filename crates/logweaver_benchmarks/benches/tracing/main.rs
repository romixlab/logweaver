//! The cost limits of `logweaver_tracing`'s subscriber (BENCH-1): a report on stdout, and a failed run when one is
//! missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench tracing`. What is measured, and how, is in [`measure`].

mod measure;

use std::process::ExitCode;

use logweaver_benchmarks::report::render;
use logweaver_benchmarks::workload::Settings;
use logweaver_testkit::alloc::Counting;
use logweaver_tracing::MarksSubscriber;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let measured = tracing::subscriber::set_global_default(MarksSubscriber::new())
        .map_err(std::io::Error::other)
        .and_then(|()| measure::measure(&Settings::default(), "subscriber"));
    let (report, code) = render("logweaver_tracing cost limits (BENCH-1)", measured);
    print!("{report}");
    code
}
