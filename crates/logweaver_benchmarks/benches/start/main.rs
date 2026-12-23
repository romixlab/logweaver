//! What logging costs a program that runs for one line, in its standard place that holds the runs before it (BENCH-5): the
//! time from its start to its end and the bytes it adds, with a report on stdout and a failed run when a limit is
//! missed.
//!
//! `cargo bench -p logweaver_benchmarks --bench start`, or with `-- --runs N` for the runs before the last measure and
//! `--per-project N` for the runs a project takes. Each run opens the project, writes one `info!` and finishes, in this
//! process: the cost of the process itself is no part of it. A run's cost grows with the runs in its project, so each
//! measure takes whole projects, the start that makes one included.

use std::ffi::OsStr;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use exact_units::Bytes;
use logweaver::places::Env;
use logweaver::{Producer, Setup, UNIT_RUNS_MAX};
use logweaver_benchmarks::latency::{Latency, Picos, per_call};
use logweaver_benchmarks::report::{Line, added, missing, render, timed};
use logweaver_marks::{Filter, Level};

/// The argument that says how many runs lie before the last measure.
const RUNS_ARG: &str = "--runs";
/// The argument that says how many runs a project takes.
const PER_PROJECT_ARG: &str = "--per-project";
/// Runs before the last measure unless [`RUNS_ARG`] says otherwise.
const RUNS_DEFAULT: u32 = 5_000;
/// Runs before each measure ahead of the last.
const COUNTS: [u32; 2] = [10, 500];
/// The program that runs for one line.
const UNIT: &str = "one_line";
/// Runs measured at each count at least, rounded up to whole projects.
const MEASURED_MIN: u32 = 64;
/// A run of one line, its project opened and closed.
const RUN_MAX: Picos = Picos::new(10_000_000_000);
/// Bytes a run of one line adds to its unit, its share of its project's first bytes included (BENCH-5).
const ADDED_MAX: Bytes<u64> = Bytes::new(32 << 10);

/// One run of a program that logs one line into its standard place under `state`.
fn run(state: &Path, per_project: NonZeroU32) -> std::io::Result<()> {
    let env = Env {
        state_home: Some(state.into()),
        ..Env::default()
    };
    let logging = Setup::unit(UNIT, Producer::new(UNIT, UNIT, "1.0.0"), &env)
        .map_err(std::io::Error::other)?
        .filter(Filter::up_to(Level::Info))
        .runs_max(Some(per_project))
        .start()
        .map_err(std::io::Error::other)?;
    logweaver_marks::info!("checked", command: str = "git status", allowed: bool = true);
    logging.finish().map(drop).map_err(std::io::Error::other)
}

/// The bytes of the files under `folder`.
fn size(folder: &Path) -> std::io::Result<u64> {
    std::fs::read_dir(folder)?.try_fold(0_u64, |sum, entry| {
        let entry = entry?;
        let meta = entry.metadata()?;
        let bytes = if meta.is_dir() {
            size(&entry.path())?
        } else {
            meta.len()
        };
        Ok(sum.saturating_add(bytes))
    })
}

/// Runs measured at a count: whole projects of `per_project` runs.
fn measured(per_project: NonZeroU32) -> u32 {
    MEASURED_MIN.next_multiple_of(per_project.get())
}

/// The lines of the runs measured once `before` runs are in the unit under `state`.
fn measure(state: &Path, before: u32, per_project: NonZeroU32) -> std::io::Result<Vec<Line>> {
    let measured = measured(per_project);
    let held = size(state)?;
    let mut samples = Vec::new();
    for _ in 0..measured {
        let mut ran = Ok(());
        samples.push(per_call(NonZeroU32::MIN, || ran = run(state, per_project)));
        ran?;
    }
    let bytes = size(state)?.saturating_sub(held).checked_div(u64::from(measured));
    let what = format!("one line after {before} runs");
    let time = match Latency::of(samples) {
        Some(latency) => timed(what.clone(), latency, RUN_MAX),
        None => missing(what.clone()),
    };
    let bytes = Bytes::new(bytes.unwrap_or(u64::MAX));
    Ok(vec![time, added(format!("{what}: added"), bytes, ADDED_MAX)])
}

/// The lines at each count of [`COUNTS`] below `last`, then at `last`.
fn report(root: &Path, last: u32, per_project: NonZeroU32) -> std::io::Result<Vec<Line>> {
    let mut lines = Vec::new();
    let mut done = 0_u32;
    for before in COUNTS.into_iter().filter(|c| *c < last).chain([last]) {
        while done < before {
            run(root, per_project)?;
            done = done.saturating_add(1);
        }
        lines.extend(measure(root, before, per_project)?);
        done = done.saturating_add(measured(per_project));
    }
    Ok(lines)
}

/// A folder of this process under the build's own, removed when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("start-{}", std::process::id()));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // a folder left behind is under the build's own, which a clean removes
        drop(std::fs::remove_dir_all(&self.0));
    }
}

/// The number after the argument `name`.
fn argument(name: &str) -> Option<u32> {
    let mut args = std::env::args_os().skip_while(|arg| arg != OsStr::new(name)).skip(1);
    args.next()?.to_str()?.parse().ok()
}

#[expect(clippy::print_stdout, reason = "the report is the bench's output")]
fn main() -> ExitCode {
    let runs = argument(RUNS_ARG).unwrap_or(RUNS_DEFAULT);
    let per_project = argument(PER_PROJECT_ARG)
        .and_then(NonZeroU32::new)
        .unwrap_or(UNIT_RUNS_MAX);
    let measured = Folder::new().and_then(|folder| report(&folder.0, runs, per_project));
    let (report, code) = render("a run of one line (BENCH-5)", measured);
    print!("{report}");
    code
}
