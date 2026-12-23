//! What logged regularly and stopped.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

use exact_units::{Count, Nanos};
use logweaver_answer::{About, Answer, Gap, Line, Order, Question, Quiet, RunEnd, RunInfo, SourceKind, Utc};

use crate::ask::Desk;
use crate::changes::unit_failed;
use crate::history::{Kinds, Rhythm, Track, apart};
use crate::journal::SYSTEMD_TARGET;
use crate::source::{Scan, Source};

/// Lines of a kind that make it regular at least.
pub(crate) const REGULAR_MIN: usize = 5;

/// How many of its usual gaps a kind is silent before it is reported.
pub(crate) const SILENT_GAPS: i64 = 3;

/// Times of a kind its usual gap is read from at most, the newest.
const TIMES_MAX: usize = 256;

/// Fills the kinds of line that came regularly and have been silent since for more than [`SILENT_GAPS`] of their
/// median gap, up to the window's end or now, whichever is earlier; the longest silent first.
///
/// A program that ended its run in order is not silent, unless a later run of it lacks the kind. A kind that comes once
/// a run is judged from run to run instead: a timer whose program ended in order is silent when no run follows. It is
/// not silent while the run of its last line goes on.
///
/// The journal keeps no runs: those of a unit in it are read from what systemd says of its starts and ends.
pub(crate) fn quiet(desk: Desk<'_>, question: &Question, answer: &mut Answer) {
    let scan = Scan {
        window: question.window,
        about: &question.about,
        sight: desk.sight,
        order: Order::Newest,
        read_max: question.limits.read_max,
    };
    let mut kinds = Kinds::new(TIMES_MAX);
    for (index, source) in desk.sources.iter().enumerate() {
        answer.gaps.extend(source.scan(scan, &mut |line| {
            kinds.add(index, line);
            ControlFlow::Continue(())
        }));
    }
    kinds.name_cut("kinds of line read", &mut answer.gaps);
    kinds.name_mixed(&mut answer.gaps);
    let end = question.window.to.min(desk.now);
    let mut silent: Vec<Silent> = kinds
        .tracks
        .into_iter()
        .filter_map(|(kind, track)| {
            let every = usual(&track.times).filter(|every| apart(track.last, end) > allowed(*every))?;
            let once_a_run = track.once_a_run();
            let Track { last, place, times, .. } = track;
            let (mut place, source) = place?;
            place.unit.clone_from(&kind.unit);
            let rests = u64::try_from(times.len()).unwrap_or(u64::MAX);
            let quiet = Quiet {
                kind,
                place,
                last,
                every: Nanos::new(every),
                count: Count::new(rests),
            };
            Some(Silent {
                run: quiet.place.run.clone(),
                quiet,
                source,
                once_a_run,
                times,
            })
        })
        .collect();
    for (index, source) in desk.sources.iter().enumerate() {
        for in_journal in [false, true] {
            let is_one = |silent: &Silent| silent.source == index && silent.is_in_journal() == in_journal;
            let found = silent.iter().filter(|silent| is_one(silent));
            let units: BTreeSet<String> = found.map(|silent| silent.quiet.place.unit.clone()).collect();
            if units.is_empty() {
                continue;
            }
            let about = About {
                units: units.into_iter().collect(),
                ..About::default()
            };
            let (runs, gaps) = if in_journal {
                runs_told(desk, question, *source, about)
            } else {
                source.runs(question.window, &about, desk.sight)
            };
            answer.gaps.extend(gaps);
            if in_journal {
                for silent in silent.iter_mut().filter(|silent| is_one(silent)) {
                    silent.join(&runs);
                }
            }
            silent.retain(|silent| !is_one(silent) || !silent.is_excused(&runs, end));
        }
    }
    // The kinds are in order already, and the sort keeps it for those silent since the same moment
    silent.sort_by_key(|silent| silent.quiet.last);
    answer.quiet.extend(silent.into_iter().map(|silent| silent.quiet));
}

/// The median gap in nanoseconds of `times`, in any order; `None` when they are too few or not regular.
fn usual(times: &[Utc]) -> Option<u64> {
    if times.len() < REGULAR_MIN {
        return None;
    }
    let mut times = times.to_vec();
    times.sort_unstable();
    let rhythm = Rhythm::of(&times)?;
    rhythm.is_regular().then(|| rhythm.usual())
}

/// The nanoseconds a kind that comes every `every` may be silent.
fn allowed(every: u64) -> u64 {
    every.saturating_mul(SILENT_GAPS.unsigned_abs())
}

/// A kind that has been silent for longer than it may be.
struct Silent {
    quiet: Quiet,
    /// Which source gave its lines.
    source: usize,
    once_a_run: bool,
    /// The run of its last line; empty when none is known.
    run: String,
    /// When it came, up to a limit.
    times: Vec<Utc>,
}

impl Silent {
    fn is_in_journal(&self) -> bool {
        self.quiet.place.source == SourceKind::Journal
    }

    /// Finds the runs of its lines by their times in `runs`, which are by start for each unit.
    fn join(&mut self, runs: &[RunInfo]) {
        let of_unit: Vec<&RunInfo> = runs
            .iter()
            .filter(|run| run.place.unit == self.quiet.place.unit)
            .collect();
        let of = |at: Utc| of_unit.iter().rev().find(|run| run.started <= at);
        let lines = self.times.len();
        let met: BTreeSet<&str> = self
            .times
            .iter()
            .filter_map(|at| of(*at))
            .map(|run| run.place.run.as_str())
            .collect();
        self.once_a_run = met.len().saturating_mul(4) >= lines.saturating_mul(3);
        self.run = of(self.quiet.last).map(|run| run.place.run.clone()).unwrap_or_default();
    }

    /// Whether `runs`, up to `end`, explain the silence: the run of its last line goes on, for a kind that comes once a
    /// run; else that run ended in order, and no later run of the program is long enough to miss the kind.
    fn is_excused(&self, runs: &[RunInfo], end: Utc) -> bool {
        let place = &self.quiet.place;
        let of_unit = || runs.iter().filter(|run| run.place.unit == place.unit);
        let Some(own) = of_unit().find(|run| run.place.run == self.run) else {
            return false;
        };
        if self.once_a_run {
            // What systemd says of an end comes again only when the run after it ends
            let of_systemd = self.is_in_journal() && self.quiet.kind.target == SYSTEMD_TARGET;
            return own.end == RunEnd::Running || of_systemd && of_unit().any(|run| run.end == RunEnd::Running);
        }
        let lacks = |run: &RunInfo| {
            let until = match run.end {
                RunEnd::Running => end,
                RunEnd::Finished | RunEnd::Killed | RunEnd::Unknown(_) => run.last.unwrap_or(run.started).min(end),
            };
            run.started > own.started && apart(run.started, until) > allowed(self.quiet.every.get())
        };
        own.end == RunEnd::Finished && !of_unit().any(lacks)
    }
}

/// The runs of the units of `about` in the window, by start for each unit, as systemd tells them in `source`.
fn runs_told(desk: Desk<'_>, question: &Question, source: &dyn Source, about: About) -> (Vec<RunInfo>, Vec<Gap>) {
    let about = About {
        targets: vec![SYSTEMD_TARGET.to_owned()],
        ..about
    };
    let scan = Scan {
        window: question.window,
        about: &about,
        sight: desk.sight,
        order: Order::Oldest,
        read_max: question.limits.read_max,
    };
    let mut units: BTreeMap<String, Told> = BTreeMap::new();
    let gaps = source.scan(scan, &mut |line| {
        units.entry(line.place.unit.clone()).or_default().add(line);
        ControlFlow::Continue(())
    });
    (units.into_values().flat_map(|told| told.runs).collect(), gaps)
}

/// The runs of one unit, from systemd's entries about it in their order.
#[derive(Default)]
struct Told {
    runs: Vec<RunInfo>,
    /// systemd said that it begins to start the unit, and not yet that it did. For a unit that runs once it says so
    /// after the end.
    begun: bool,
}

impl Told {
    fn add(&mut self, line: Line) {
        let result = line.field("job_result");
        let done = result == Some("done");
        let job = line.field("job_type");
        let is_start = job == Some("start");
        let stopped = done && matches!(job, Some("stop" | "restart"));
        if unit_failed(&line) {
            self.begun = false;
            self.end(line, RunEnd::Killed);
        } else if stopped || line.field("unit_result") == Some("success") {
            self.end(line, RunEnd::Finished);
        } else if is_start && result.is_none() {
            self.begun = true;
            self.start(line);
        } else if is_start && done && !std::mem::take(&mut self.begun) {
            self.start(line);
        }
    }

    fn start(&mut self, line: Line) {
        let mut place = line.place;
        place.run = self.runs.len().to_string();
        self.runs.push(RunInfo {
            place,
            version: String::new(),
            started: line.at,
            end: RunEnd::Running,
            last: None,
            last_lines: Vec::new(),
            threads: Vec::new(),
            lanes: None,
        });
    }

    /// Ends the run that goes on. An end is told by more than one entry: the first counts.
    fn end(&mut self, line: Line, end: RunEnd) {
        let at = line.at;
        if self.runs.is_empty() {
            // It started before the window
            let started = Line {
                at: Utc(i64::MIN),
                ..line
            };
            self.start(started);
        }
        if let Some(run) = self.runs.last_mut().filter(|run| run.end == RunEnd::Running) {
            run.end = end;
            run.last = Some(at);
        }
    }
}
