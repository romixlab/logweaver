//! What a span costs in `tracing` stacks that record nothing, beside `logweaver_tracing`'s subscriber and both forms
//! of its layer: the floor each form stands on (CAP-19).
//!
//! `cargo bench -p logweaver_benchmarks --bench tracing_floor`. A stack is installed as the process's default, as in
//! the benches of BENCH-1, so each one runs in a process of its own: the bench runs itself once per stack and prints
//! each one's report. A span is `info_span!` entered and dropped. Its lines have no limit. A stack that records
//! nothing reads no clock, so its time is raw. A stack that records marks shows it raw and net of two reads of the
//! marks' clock, as BENCH-2's.

use std::num::NonZeroU32;
use std::process::{Command, ExitCode};

use logweaver_benchmarks::latency::{self, Latency};
use logweaver_benchmarks::report::{Line, floor, missing, render};
use logweaver_benchmarks::workload::{Settings, on, sampled};
use logweaver_marks::{Filter, Level, set_filter};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;

/// The argument that names the stack a run of the bench measures.
const STACK_ARG: &str = "--stack";

/// The stacks, by the name a run is given, and what each is.
///
/// A Registry alone is not one: it frees a span's slot only under a layer, so it would measure a leak.
const STACKS: [(&str, &str); 6] = [
    ("noop", "a Registry and a no-op layer"),
    (
        "noop-layer-filter",
        "a Registry and a no-op layer with a per-layer filter (LevelFilter)",
    ),
    (
        "noop-global-filter",
        "a Registry, a global filter (LevelFilter) and a no-op layer",
    ),
    ("subscriber", "the subscriber of `logweaver_tracing`"),
    (
        "layer",
        "a Registry and the layer of `logweaver_tracing`, the stack's global filter",
    ),
    (
        "layer-own-filter",
        "a Registry and the layer of `logweaver_tracing` behind its own per-layer filter",
    ),
];

/// A layer that does nothing.
struct Noop;

impl<S: tracing::Subscriber> Layer<S> for Noop {}

/// One span as a library writes it: made, entered, left at the end of its scope and closed.
#[inline(always)]
fn one_span() {
    let _span = tracing::info_span!("bench.span").entered();
}

/// Installs the stack named `name` as the process's default; whether it records marks.
fn install(name: &str) -> std::io::Result<bool> {
    use tracing::subscriber::set_global_default as install;
    let registry = tracing_subscriber::registry();
    let marks = match name {
        "noop" => install(registry.with(Noop)).map(|()| false),
        "noop-layer-filter" => install(registry.with(Noop.with_filter(LevelFilter::TRACE))).map(|()| false),
        "noop-global-filter" => install(registry.with(LevelFilter::TRACE).with(Noop)).map(|()| false),
        "subscriber" => install(logweaver_tracing::MarksSubscriber::new()).map(|()| true),
        "layer" => install(registry.with(logweaver_tracing::layer())).map(|()| true),
        "layer-own-filter" => install(registry.with(logweaver_tracing::layer_own_filter())).map(|()| true),
        _ => return Err(std::io::Error::other(format!("no stack named {name}"))),
    };
    marks.map_err(std::io::Error::other)
}

/// The lines of the stack named `name`, installed in this process.
fn measure(settings: &Settings, name: &str) -> std::io::Result<Vec<Line>> {
    let marks = install(name)?;
    set_filter(Filter::up_to(Level::Trace));
    let clock = latency::clock_read(settings.batches, settings.calls_off);
    let mut lines = Vec::new();
    for threads in [NonZeroU32::MIN, settings.threads] {
        let what = if threads == NonZeroU32::MIN {
            "info_span! on, 1 thread".to_owned()
        } else {
            format!("info_span! on, {threads} threads at once")
        };
        // A stack that records marks is drained meanwhile, as in BENCH-1.
        let measured = if marks {
            on(settings, threads, NonZeroU32::MIN, one_span)?.map(|spans| spans.latency)
        } else {
            Latency::of(sampled(settings, threads, one_span))
        };
        lines.push(match measured {
            Some(_) if marks && clock.is_none() => missing(format!("{what}: clock read")),
            Some(latency) => floor(what, latency, clock.filter(|_| marks)),
            None => missing(what),
        });
    }
    Ok(lines)
}

/// Runs this bench once per stack, each in a process of its own; a failure when one fails.
fn each_stack() -> std::io::Result<bool> {
    let bench = std::env::current_exe()?;
    let mut all = true;
    for (name, _) in STACKS {
        all &= Command::new(&bench).args([STACK_ARG, name]).status()?.success();
    }
    Ok(all)
}

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let mut args = std::env::args().skip_while(|arg| arg != STACK_ARG).skip(1);
    let Some(name) = args.next() else {
        return match each_stack() {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                print!("{}", render("tracing floor (CAP-19)", Err(error)).0);
                ExitCode::FAILURE
            }
        };
    };
    let what = STACKS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(name.as_str(), |(_, what)| what);
    let (report, code) = render(
        &format!("tracing floor (CAP-19): {what}"),
        measure(&Settings::default(), &name),
    );
    print!("{report}");
    code
}
