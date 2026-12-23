//! How runs ended, their last lines and what they lost.
//!
//! What a run lost is on a track of its own ([`tracks::LOSSES`]), written by the drain that saw it. Some items count
//! the records since the drain before, others all since the process started: those are taken newest less oldest.

use std::collections::BTreeMap;
use std::error::Error;
use std::ops::ControlFlow;

use eventfull_store::StoreError;
use eventfull_time::{At, ClockKey, Tick};
use exact_units::{Count, units};
use logweaver::tracks;
use logweaver_answer::{
    About, Gap, LaneUse, LanesUse, Line, LostBy, Order, Place, RunInfo, Sight, SourceKind, ThreadUse, Utc, Window,
};
use logweaver_core::{LossOwned, WriterLimits};
use shrink_wrap::prelude::*;

use crate::align::Clocks;
use crate::find::{Log, RunAt};
use crate::opens::{OpenError, OpenRun, Opens, side_by_side, unread};
use crate::runs::{run_lines, run_text};
use crate::source::Scan;

/// Lines of a run's end an answer gives.
pub const LAST_LINES_MAX: usize = 20;

/// Threads of a run an answer gives: those with the most records.
const THREADS_MAX: usize = 100;

/// Records of a run looked at for its last lines.
const LAST_READ_MAX: Count<units::Record, u64> = Count::new(10_000);

/// What `log`'s runs are, how each ended, its last [`LAST_LINES_MAX`] lines and what its threads logged; and the
/// records its writer counted as lost, by where they were lost ([`Gap::Lost`]).
///
/// Threads without a name share lanes, so they are given as one, named [`tracks::SHARED`]. Of more than 100 threads
/// those with the most records are given.
pub fn ends(host: &str, log: &Log, sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
    let runs: Vec<_> = log.runs.iter().map(|run| (log, run)).collect();
    ends_of(&Opens::default(), host, &runs, sight)
}

/// [`ends`] of `runs`, each with its log, in their order: read side by side and taken from `opens`.
pub(crate) fn ends_of(opens: &Opens, host: &str, runs: &[(&Log, &RunAt)], sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
    let ended = side_by_side(runs, |(log, run)| end_of(opens, host, log, run, sight));
    let (infos, gaps): (Vec<_>, Vec<_>) = ended.into_iter().unzip();
    (infos, gaps.into_iter().flatten().collect())
}

fn end_of(opens: &Opens, host: &str, log: &Log, run: &RunAt, sight: Sight) -> (RunInfo, Vec<Gap>) {
    let place = place(host, log, run);
    // What of the pieces does not open is named by the read of the lines
    let (last_lines, mut gaps) = last_lines(opens, host, log, run, sight);
    let mut threads = Vec::new();
    if let Ok(open) = opens.run(run.id, &run.pieces) {
        gaps.extend(lost_in(&open, &place, log, run, WHOLE));
        match threads_of(&open, run) {
            Ok(found) => threads = found,
            Err(e) => gaps.push(unread(&log.path, &e)),
        }
    }
    if threads.len() > THREADS_MAX {
        gaps.push(Gap::Cut {
            what: format!("threads of {} run {}", place.unit, place.run),
            given: count(THREADS_MAX),
            of: Some(count(threads.len())),
        });
        threads.truncate(THREADS_MAX);
    }
    let info = RunInfo {
        place,
        version: run.version.clone(),
        started: run.started,
        end: run.end,
        last: run.last,
        last_lines,
        threads,
        lanes: None,
    };
    (info, gaps)
}

/// What `log`'s runs are and the lanes each uses, of how many it may ([`RunInfo::lanes`]); and the records its writer
/// counted as lost, a record without a lane among them ([`LostBy::Writer`]).
///
/// The last lines and the threads are left out: [`ends`] gives them. A run whose first pieces are gone counts the lanes
/// its other pieces describe.
pub fn lanes(host: &str, log: &Log) -> (Vec<RunInfo>, Vec<Gap>) {
    let runs: Vec<_> = log.runs.iter().map(|run| (log, run)).collect();
    lanes_of(&Opens::default(), host, &runs)
}

/// [`lanes`] of `runs`, each with its log, in their order: read side by side and taken from `opens`.
pub(crate) fn lanes_of(opens: &Opens, host: &str, runs: &[(&Log, &RunAt)]) -> (Vec<RunInfo>, Vec<Gap>) {
    let used = side_by_side(runs, |(log, run)| lanes_in(opens, host, log, run));
    let (infos, gaps): (Vec<_>, Vec<_>) = used.into_iter().unzip();
    (infos, gaps.into_iter().flatten().collect())
}

fn lanes_in(opens: &Opens, host: &str, log: &Log, run: &RunAt) -> (RunInfo, Vec<Gap>) {
    let place = place(host, log, run);
    let (lanes, gaps) = match opens.run(run.id, &run.pieces) {
        Ok(open) => {
            let mut gaps = open.gaps.clone();
            gaps.extend(lost_in(&open, &place, log, run, WHOLE));
            let lanes = lanes_use(&open, run);
            let lanes = lanes.map_err(|e| gaps.push(unread(&log.path, &*e))).ok();
            (lanes, gaps)
        }
        // Trimmed since it was listed
        Err(OpenError::Gone) => (None, Vec::new()),
        Err(e) => (None, vec![unread(&log.path, &e)]),
    };
    let info = RunInfo {
        place,
        version: run.version.clone(),
        started: run.started,
        end: run.end,
        last: run.last,
        last_lines: Vec::new(),
        threads: Vec::new(),
        lanes,
    };
    (info, gaps)
}

/// The lanes of `run`, opened as `open`, and the limit its writer kept to.
fn lanes_use(open: &OpenRun, run: &RunAt) -> Result<LanesUse, Box<dyn Error>> {
    let mut lanes = Vec::new();
    for (lane, thread) in open.run.lanes.iter().zip(open.names.iter()) {
        let reads = open.run.chain.event_reads(lane.track)?;
        // Out of the maps' reach: as near as the run itself is known
        let first = reads.extent();
        let first = first.map(|(first, _)| on_utc(&open.clocks, lane.clock, first).unwrap_or(run.started));
        let last = reads.latest_end();
        let last = last.map(|last| {
            on_utc(&open.clocks, lane.clock, last)
                .or(run.last)
                .unwrap_or(run.started)
        });
        lanes.push(LaneUse {
            thread: thread.clone(),
            depth: lane.depth,
            records: Count::new(reads.len()),
            first,
            last,
        });
    }
    lanes.sort_by_key(|lane| (lane.first.is_none(), lane.first));
    Ok(LanesUse {
        used: count(lanes.len()),
        max: limits_of(open)?.map(|limits| limits.lanes_max),
        lanes,
    })
}

/// The limits the writer of a run kept to; `None` for a run written before they were saved.
fn limits_of(open: &OpenRun) -> Result<Option<WriterLimits>, Box<dyn Error>> {
    let chain = &open.run.chain;
    let described = chain.described();
    let Some(def) = described.tracks.values().find(|def| def.label == tracks::LIMITS) else {
        return Ok(None);
    };
    let mut newest = None;
    for (_, value) in chain.state_records(def.number.get())? {
        let limits = WriterLimits::from_ww_bytes(&value)
            .map_err(|e| format!("the limits of its writer do not decode: {e:?}"))?;
        newest = Some(limits);
    }
    Ok(newest)
}

/// All of time.
const WHOLE: Window = Window {
    from: Utc(i64::MIN),
    to: Utc(i64::MAX),
};

/// The records of `run` that were lost in `window`, a [`Gap::Lost`] per place where they were lost.
///
/// A loss is dated by the drain that saw it, a moment after the records. One without a time on UTC counts as in the
/// window. Pieces that do not open are not named here: the read of the run's lines names them.
pub(crate) fn losses(opens: &Opens, host: &str, log: &Log, run: &RunAt, window: Window) -> Vec<Gap> {
    opens.run(run.id, &run.pieces).map_or_else(
        |_| Vec::new(),
        |open| lost_in(&open, &place(host, log, run), log, run, window),
    )
}

fn place(host: &str, log: &Log, run: &RunAt) -> Place {
    Place {
        host: host.to_owned(),
        unit: log.unit.clone(),
        source: SourceKind::Run,
        run: run_text(&run.id),
    }
}

fn count<U>(n: usize) -> Count<U, u64> {
    Count::new(u64::try_from(n).unwrap_or(u64::MAX))
}

/// The last lines of `run`, the oldest first, and what of it does not read.
fn last_lines(opens: &Opens, host: &str, log: &Log, run: &RunAt, sight: Sight) -> (Vec<Line>, Vec<Gap>) {
    let about = About::default();
    let scan = Scan {
        window: WHOLE,
        about: &about,
        sight,
        order: Order::Newest,
        read_max: LAST_READ_MAX,
    };
    let mut lines = Vec::new();
    let gaps = run_lines(opens, host, log, run, scan, &mut |line| {
        lines.push(line);
        if lines.len() < LAST_LINES_MAX {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    });
    lines.reverse();
    (lines, gaps)
}

/// What the threads of `run`, opened as `open`, logged: those with the most records first, then by name.
fn threads_of(open: &OpenRun, run: &RunAt) -> Result<Vec<ThreadUse>, StoreError> {
    let mut uses: BTreeMap<&str, (u64, Utc, Utc)> = BTreeMap::new();
    for (lane, thread) in open.run.lanes.iter().zip(open.names.iter()) {
        let reads = open.run.chain.event_reads(lane.track)?;
        let (Some((first, _)), Some(last)) = (reads.extent(), reads.latest_end()) else {
            continue;
        };
        // Out of the maps' reach: as near as the run itself is known
        let first = on_utc(&open.clocks, lane.clock, first).unwrap_or(run.started);
        let last = on_utc(&open.clocks, lane.clock, last).or(run.last).unwrap_or(first);
        let is_nameless = thread.is_empty() || tracks::is_shared(thread);
        let thread = if is_nameless { tracks::SHARED } else { thread.as_str() };
        let held = uses.entry(thread).or_insert((0, first, last));
        *held = (held.0.saturating_add(reads.len()), held.1.min(first), held.2.max(last));
    }
    let mut threads: Vec<ThreadUse> = uses
        .into_iter()
        .map(|(thread, (records, first, last))| ThreadUse {
            thread: thread.to_owned(),
            records: Count::new(records),
            first,
            last,
        })
        .collect();
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.records.get()));
    Ok(threads)
}

fn on_utc(clocks: &Clocks, clock: ClockKey, tick: i64) -> Option<Utc> {
    let mapped = clocks.align(At::new(clock, Tick(tick))).ok()?;
    Some(Utc(mapped.at.tick.0))
}

/// The gaps of what `run`, opened as `open`, lost in `window`, and one when its losses do not read.
fn lost_in(open: &OpenRun, place: &Place, log: &Log, run: &RunAt, window: Window) -> Vec<Gap> {
    let mut tally = Tally::default();
    let read = read_losses(open, window, &mut tally);
    let mut gaps = tally.gaps(place, run.has_beginning);
    if let Err(e) = read {
        gaps.push(unread(&log.path, &*e));
    }
    gaps
}

fn read_losses(open: &OpenRun, window: Window, tally: &mut Tally) -> Result<(), Box<dyn Error>> {
    let chain = &open.run.chain;
    let described = chain.described();
    let Some(def) = described.tracks.values().find(|def| def.label == tracks::LOSSES) else {
        return Ok(());
    };
    let Some(clock) = described.clocks.get(&def.clock.get()).map(|clock| clock.key()) else {
        return Err("the track of its losses names a clock the run does not define".into());
    };
    let reads = chain.event_reads(eventfull_store::describe::track_def_id(def))?;
    for item in reads.iter_items(reads.lower_bound(i64::MIN)?..reads.end_ordinal()) {
        let item = item?;
        let at = on_utc(&open.clocks, clock, item.start);
        if at.is_some_and(|at| at >= window.to) {
            continue;
        }
        let loss = LossOwned::from_ww_bytes_owned(&item.payload)
            .map_err(|e| format!("a count of lost records does not decode: {e:?}"))?;
        tally.add(loss, at.is_none_or(|at| at >= window.from));
    }
    Ok(())
}

/// A count since the process started: the first one kept, the newest before the window and the newest of all.
#[derive(Clone, Copy, Default)]
struct Total {
    first: Option<u64>,
    before: Option<u64>,
    newest: u64,
}

impl Total {
    fn set(&mut self, value: u64, is_inside: bool) {
        self.first.get_or_insert(value);
        self.newest = self.newest.max(value);
        if !is_inside {
            self.before = self.before.max(Some(value));
        }
    }

    /// How much it grew in the window.
    ///
    /// Without a count before the window it grew from 0 when the run's beginning is kept. Else the counts before it
    /// may be trimmed, so the first one kept says what was lost by then, at a time that is not known.
    fn inside(self, has_beginning: bool) -> u64 {
        let base = self.before.or(self.first.filter(|_| !has_beginning));
        self.newest.saturating_sub(base.unwrap_or(0))
    }
}

/// What a run lost in a window, by where.
#[derive(Default)]
struct Tally {
    /// Dropped on full buffers, summed over the threads' drains.
    threads: u64,
    /// The same drops as the marks count them, with those of threads whose buffer was gone.
    marks: Total,
    writer: Total,
    echo: Total,
    targets: BTreeMap<String, u64>,
    unregistered: Total,
    args: Total,
    trips: Total,
    /// Losses of a kind this version does not know, one for each record of them.
    unknown: u64,
}

impl Tally {
    /// Counts `loss`, which lies in the window or before it.
    fn add(&mut self, loss: LossOwned, is_inside: bool) {
        match loss {
            LossOwned::Thread { dropped, .. } => {
                if is_inside {
                    self.threads = self.threads.saturating_add(dropped.get());
                }
            }
            LossOwned::Target { target, dropped, .. } => {
                if is_inside {
                    let held = self.targets.entry(target).or_default();
                    *held = held.saturating_add(dropped.get());
                }
            }
            LossOwned::Marks {
                dropped,
                args_lost,
                unregistered,
            } => {
                self.marks.set(dropped.get(), is_inside);
                self.args.set(args_lost.get(), is_inside);
                self.unregistered.set(unregistered.get(), is_inside);
            }
            LossOwned::Writer { records } => self.writer.set(records.get(), is_inside),
            LossOwned::Echo { lines } => self.echo.set(lines.get(), is_inside),
            LossOwned::RoundTrips { trips } => self.trips.set(trips.get(), is_inside),
            LossOwned::Unknown(_) => self.unknown = self.unknown.saturating_add(u64::from(is_inside)),
        }
    }

    /// A gap per place where something was lost, of a run whose beginning is kept or is not.
    fn gaps(self, place: &Place, has_beginning: bool) -> Vec<Gap> {
        let inside = |total: Total| total.inside(has_beginning);
        let other = |what: &str| LostBy::Other(what.to_owned());
        // Both count the same drops, so they are not added
        let buffer = self.threads.max(inside(self.marks));
        let mut lost = vec![(LostBy::Buffer, buffer), (LostBy::Writer, inside(self.writer))];
        lost.extend(self.targets.into_iter().map(|(target, n)| (LostBy::Budget(target), n)));
        lost.extend([
            (LostBy::Echo, inside(self.echo)),
            (other("too many callsites"), inside(self.unregistered)),
            (other("arguments left out"), inside(self.args)),
            (other("round trips to peers"), inside(self.trips)),
            (other("of a kind this version does not know"), self.unknown),
        ]);
        let lost = lost.into_iter().filter(|(_, n)| *n > 0);
        lost.map(|(by, n)| Gap::Lost {
            place: place.clone(),
            by,
            count: Count::new(n),
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Bytes;
    use logweaver_core::ThreadId;

    use super::*;

    fn place() -> Place {
        Place {
            host: "north".to_owned(),
            unit: "mailer".to_owned(),
            source: SourceKind::Run,
            run: "1".to_owned(),
        }
    }

    /// What is lost of `losses`, each said to lie in the window or before it, by a run whose beginning is kept.
    fn lost(losses: impl IntoIterator<Item = (LossOwned, bool)>) -> Vec<(LostBy, u64)> {
        lost_by(losses, true)
    }

    fn lost_by(losses: impl IntoIterator<Item = (LossOwned, bool)>, has_beginning: bool) -> Vec<(LostBy, u64)> {
        let mut tally = Tally::default();
        for (loss, is_inside) in losses {
            tally.add(loss, is_inside);
        }
        let gaps = tally.gaps(&place(), has_beginning).into_iter();
        gaps.filter_map(|gap| match gap {
            Gap::Lost { by, count, .. } => Some((by, count.get())),
            _ => None,
        })
        .collect()
    }

    fn marks(dropped: u64, args: u64, unregistered: u64) -> LossOwned {
        LossOwned::Marks {
            dropped: Count::new(dropped),
            args_lost: Count::new(args),
            unregistered: Count::new(unregistered),
        }
    }

    fn thread(dropped: u64) -> LossOwned {
        LossOwned::Thread {
            thread: ThreadId::new(1).unwrap(),
            dropped: Count::new(dropped),
        }
    }

    fn target(target: &str, dropped: u64) -> LossOwned {
        LossOwned::Target {
            target: target.to_owned(),
            dropped: Count::new(dropped),
            bytes: Bytes::new(0),
        }
    }

    #[test]
    fn nothing_lost_is_no_gap() {
        assert_eq!(lost([]), []);
        assert_eq!(lost([(marks(0, 0, 0), true)]), []);
    }

    #[test]
    fn drops_of_a_drain_add_up_and_those_before_the_window_do_not_count() {
        let found = lost([
            (thread(5), false),
            (thread(2), true),
            (thread(3), true),
            (target("app::b", 1), true),
            (target("app::a", 4), true),
            (target("app::b", 6), true),
            (target("app::c", 9), false),
        ]);
        let budget = |target: &str| LostBy::Budget(target.to_owned());
        assert_eq!(
            found,
            [(LostBy::Buffer, 5), (budget("app::a"), 4), (budget("app::b"), 7)]
        );
    }

    #[test]
    fn a_total_since_the_start_counts_its_growth_in_the_window() {
        let writer = |n| LossOwned::Writer { records: Count::new(n) };
        let echo = |n| LossOwned::Echo { lines: Count::new(n) };
        let found = lost([
            (writer(4), false),
            (writer(9), true),
            (writer(10), true),
            (echo(3), false),
            (LossOwned::RoundTrips { trips: Count::new(2) }, true),
        ]);
        let trips = LostBy::Other("round trips to peers".to_owned());
        assert_eq!(
            found,
            [(LostBy::Writer, 6), (trips, 2)],
            "the echo lost none in the window"
        );
    }

    #[test]
    fn a_total_of_a_run_without_its_beginning_counts_from_the_first_one_kept() {
        let writer = |n| LossOwned::Writer { records: Count::new(n) };
        let kept = || [(writer(900), true), (writer(902), true)];
        assert_eq!(
            lost_by(kept(), false),
            [(LostBy::Writer, 2)],
            "900 were lost at a time nothing tells"
        );
        assert_eq!(lost_by(kept(), true), [(LostBy::Writer, 902)]);
        let before = [(writer(900), false), (writer(901), false), (writer(905), true)];
        assert_eq!(lost_by(before, false), [(LostBy::Writer, 4)]);
    }

    #[test]
    fn a_drop_two_items_count_is_counted_once() {
        let found = lost([(thread(3), true), (marks(5, 1, 2), true)]);
        let other = |what: &str| LostBy::Other(what.to_owned());
        assert_eq!(
            found,
            [
                (LostBy::Buffer, 5),
                (other("too many callsites"), 2),
                (other("arguments left out"), 1),
            ]
        );
    }
}
