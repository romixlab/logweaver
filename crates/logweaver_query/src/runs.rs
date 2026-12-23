//! The runs of programs as a source of lines.
//!
//! A scan merges by time: each lane of each run is read a batch at a time from the edge of the window the order asks
//! for, and the lanes' next records wait in one ordered set. A run is entered when its time comes, and left after its
//! last record in the window. What is opened stays in the source's `Opens`, for the next question.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{EventItem, ProjectPieces, StoreError};
use eventfull_time::{At, Tick, TickSpan};
use exact_units::{Bytes, Count, Nanos, units};
use logweaver_answer::{About, Gap, Line, Order, Place, RunEnd, RunInfo, Sight, SourceKind, Utc, Window};
use logweaver_core::{MarkKind, Piece, SpanId, SpanTrace, pieces};

use crate::align::Clocks;
use crate::ends;
use crate::filter::Filter;
use crate::find::{self, Found, Log, RunAt};
use crate::join::{Lane, Run};
use crate::opens::{Opens, causes};
use crate::scan::{self, LaneNo, Nest, Nested};
use crate::sites::{self, Sites};
use crate::source::{Begin, Each, Scan, Source};

/// Records the first batch of a lane looks at; each batch after it looks at twice as many, up to [`BATCH_MAX`].
const BATCH_FIRST: Count<units::Record, u64> = Count::new(64);

/// Records a batch of a lane looks at most, and so the lines of a lane held at once.
const BATCH_MAX: Count<units::Record, u64> = Count::new(1024);

/// What a scan's limit cuts, as the gap names it.
const RECORDS_READ: &str = "records of the runs read";

/// How long before a run's stated start, and after its stated end, a record of it may lie: it is opened that early.
const RUN_EDGE: Nanos<i64> = Nanos::new(60_000_000_000);

/// The runs under the standard places of a PC.
///
/// It keeps what it opened, so one source answers several questions faster than one source each. A clone shares it.
#[derive(Clone, Debug)]
pub struct RunSource {
    host: String,
    roots: Vec<PathBuf>,
    opens: Arc<Opens>,
}

impl RunSource {
    /// The runs under `roots` ([`logweaver::places::Env::roots`]) of the PC named `host`.
    pub fn new(host: impl Into<String>, roots: Vec<PathBuf>) -> Self {
        Self {
            host: host.into(),
            roots,
            opens: Arc::default(),
        }
    }

    /// The logs with runs in `window` that `filter` lets through.
    pub(crate) fn found(&self, window: Window, filter: &Filter) -> Found {
        find::find_in(&self.opens, &self.roots, &self.host, window, filter)
    }
}

/// The runs of `found`, each with its log.
fn runs_of(found: &Found) -> Vec<(&Log, &RunAt)> {
    let logs = found.logs.iter();
    logs.flat_map(|log| log.runs.iter().map(move |run| (log, run)))
        .collect()
}

/// Hands the lines of one run of `log` that pass `scan` to `each`, in the scan's order: what [`RunSource`] merges over
/// runs, and what [`crate::ends`] reads a run's last lines with.
///
/// The records the run's writer counted as lost are not among the gaps: [`crate::ends`] reads them.
pub(crate) fn run_lines(
    opens: &Opens,
    host: &str,
    log: &Log,
    run: &RunAt,
    scan: Scan<'_>,
    each: &mut Each<'_>,
) -> Vec<Gap> {
    let filter = Filter::new(scan.about);
    Merge::new(opens, host, vec![(log, run)], scan, &filter).run(each).0
}

/// The text of run id `id`, which names the run in [`Place::run`]: its record's hash and its nonce in hex.
pub(crate) fn run_text(id: &RunId) -> String {
    format!("{:032x}-{:016x}", u128::from_be_bytes(id.record), id.nonce)
}

impl Source for RunSource {
    /// Reads the runs [`crate::find::find`] gives, the lanes of each merged by time.
    ///
    /// A record's time is put on UTC by its run's own map. A lane is entered at the window's start by its time index,
    /// a callsite [`crate::filter::Filter::callsite`] refuses is not decoded, and a value the asker may not see is
    /// replaced by its shape, by the privacy its field's definition gives. A record without a trace of its own takes
    /// that of the nearest span around it on its thread.
    ///
    /// The records lost are told of the runs it opened only: a scan that stops early leaves runs unopened.
    ///
    /// Where a wall clock was set back inside the window, the lines of a run keep the order they were logged in.
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap> {
        let filter = Filter::new(scan.about);
        let found = self.found(scan.window, &filter);
        let picked = runs_of(&found);
        let (unread, opened) = Merge::new(&self.opens, &self.host, picked.clone(), scan, &filter).run(each);
        let mut gaps = found.gaps.clone();
        gaps.extend(unread);
        for (log, run) in opened.into_iter().filter_map(|run| picked.get(run.0)) {
            gaps.extend(ends::losses(&self.opens, &self.host, log, run, scan.window));
        }
        gaps
    }

    fn runs(&self, window: Window, about: &About, sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
        let found = self.found(window, &Filter::new(about));
        let (mut runs, unread) = ends::ends_of(&self.opens, &self.host, &runs_of(&found), sight);
        runs.sort_by_key(|run| run.started);
        let mut gaps = found.gaps;
        gaps.extend(unread);
        (runs, gaps)
    }

    fn lanes(&self, window: Window, about: &About) -> (Vec<RunInfo>, Vec<Gap>) {
        let found = self.found(window, &Filter::new(about));
        let (mut runs, unread) = ends::lanes_of(&self.opens, &self.host, &runs_of(&found));
        runs.sort_by_key(|run| run.started);
        let mut gaps = found.gaps;
        gaps.extend(unread);
        (runs, gaps)
    }

    fn begins(&self) -> Vec<Begin> {
        find::begins(&self.opens, &self.roots, &self.host)
    }
}

/// What every run of a merge is read for.
#[derive(Clone, Copy)]
struct Asked<'q> {
    opens: &'q Opens,
    host: &'q str,
    scan: Scan<'q>,
    filter: &'q Filter,
}

impl Asked<'_> {
    fn newest(&self) -> bool {
        self.scan.order == Order::Newest
    }
}

/// The place of a run among those picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RunNo(usize);

/// The place of a cursor among those of its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CursorNo(usize);

/// The next record of a lane: its time, its run, its cursor in the run. The order of these
/// is the order of the lines, and the newest first is its exact reverse.
type Head = (i64, RunNo, CursorNo);

/// Runs merged by time.
struct Merge<'q> {
    asked: Asked<'q>,
    picked: Vec<(&'q Log, &'q RunAt)>,
    /// The runs not opened yet, by the time from which a record of theirs may come; the next one last.
    waiting: Vec<(i64, RunNo)>,
    heads: BTreeSet<Head>,
    open: BTreeMap<RunNo, Opened>,
    /// What could not be read of each run that opened, by its place.
    gaps: BTreeMap<RunNo, Vec<Gap>>,
    /// A gap for each run that did not open.
    unopened: Vec<Gap>,
    read: Count<units::Record, u64>,
}

impl<'q> Merge<'q> {
    fn new(
        opens: &'q Opens,
        host: &'q str,
        picked: Vec<(&'q Log, &'q RunAt)>,
        scan: Scan<'q>,
        filter: &'q Filter,
    ) -> Self {
        let asked = Asked {
            opens,
            host,
            scan,
            filter,
        };
        let edge = |run: &RunAt| match run.end {
            _ if !asked.newest() => run.started.0.saturating_sub(RUN_EDGE.get()),
            RunEnd::Finished | RunEnd::Killed => run
                .last
                .map_or(scan.window.to.0, |last| last.0.saturating_add(RUN_EDGE.get())),
            // It may still log
            _ => scan.window.to.0,
        };
        let numbered = picked.iter().enumerate();
        let mut waiting: Vec<_> = numbered.map(|(no, (_, run))| (edge(run), RunNo(no))).collect();
        waiting.sort_unstable();
        if !asked.newest() {
            waiting.reverse();
        }
        Self {
            asked,
            picked,
            waiting,
            heads: BTreeSet::new(),
            open: BTreeMap::new(),
            gaps: BTreeMap::new(),
            unopened: Vec::new(),
            read: Count::new(0),
        }
    }

    /// Hands the lines to `each`; the gaps, and the places of the runs that opened.
    fn run(mut self, each: &mut Each<'_>) -> (Vec<Gap>, Vec<RunNo>) {
        let mut cut = false;
        while let Some((at, no, cursor)) = self.next() {
            let Some(run) = self.open.get_mut(&no) else {
                continue;
            };
            let Some(looked) = run.take(cursor) else {
                continue;
            };
            let read = self.read.saturating_add(looked.records);
            if read > self.asked.scan.read_max {
                self.read = self.asked.scan.read_max;
                cut = true;
                break;
            }
            self.read = read;
            if let Met::Line(line) = looked.met
                && each(*line).is_break()
            {
                break;
            }
            match run.head(cursor, &self.asked, Some(at)) {
                Some(at) => {
                    self.heads.insert((at, no, cursor));
                }
                None if run.is_done() => self.close(no),
                None => {}
            }
        }
        while let Some((&no, _)) = self.open.first_key_value() {
            self.close(no);
        }
        let opened = self.gaps.keys().copied().collect();
        let mut gaps: Vec<Gap> = self.gaps.into_values().flatten().chain(self.unopened).collect();
        if cut {
            gaps.push(Gap::Cut {
                what: RECORDS_READ.to_owned(),
                given: Count::new(self.read.get()),
                of: None,
            });
        }
        (gaps, opened)
    }

    /// Takes the next head, after it opened the runs that may hold an earlier one.
    fn next(&mut self) -> Option<Head> {
        loop {
            let head = if self.asked.newest() {
                self.heads.last()
            } else {
                self.heads.first()
            };
            let head = head.copied();
            let due = self.waiting.pop_if(|(edge, _)| {
                head.is_none_or(|(at, ..)| if self.asked.newest() { *edge >= at } else { *edge <= at })
            });
            let Some((_, no)) = due else {
                return head.inspect(|head| {
                    self.heads.remove(head);
                });
            };
            self.open(no);
        }
    }

    /// Opens run `no` and puts its lanes' first records among the heads.
    fn open(&mut self, no: RunNo) {
        let Some((log, run)) = self.picked.get(no.0) else {
            return;
        };
        match Opened::new(&self.asked, log, run) {
            Ok(mut opened) => {
                for cursor in (0..opened.cursors.len()).map(CursorNo) {
                    if let Some(at) = opened.head(cursor, &self.asked, None) {
                        self.heads.insert((at, no, cursor));
                    }
                }
                let done = opened.is_done();
                self.open.insert(no, opened);
                if done {
                    self.close(no);
                }
            }
            Err(why) => {
                let what = log.path.display().to_string();
                self.unopened.push(Gap::Unreadable { what, why });
            }
        }
    }

    /// Closes run `no` and keeps its gaps.
    fn close(&mut self, no: RunNo) {
        if let Some(run) = self.open.remove(&no) {
            self.gaps.insert(no, run.gaps(self.asked.host));
        }
    }
}

/// A run being read.
struct Opened {
    place: Place,
    run: Arc<Run<ProjectPieces>>,
    /// The name of each lane's thread.
    names: Arc<[String]>,
    sites: Arc<Sites>,
    /// The callsites the filter lets through, by number.
    passing: BTreeSet<u32>,
    clocks: Arc<Clocks>,
    cursors: Vec<Cursor>,
    faults: Faults,
}

/// Where the reading of a stretch of a lane is.
struct Cursor {
    /// Its lane.
    lane: LaneNo,
    /// The records not looked at yet, by number.
    todo: Range<u64>,
    /// Records looked at, the next one first.
    batch: VecDeque<Looked>,
    /// Records the next batch looks at.
    batch_records: Count<units::Record, u64>,
}

/// A stretch of a lane looked at: refused records, if any, then the one that was kept.
struct Looked {
    /// The time of its last record on UTC.
    at: i64,
    met: Met,
    /// The records in it.
    records: Count<units::Record, u64>,
}

/// What the last record of a stretch looked at was.
enum Met {
    /// The filter or the window refused it before its arguments were decoded: the batch ends here.
    Passed,
    /// A record decoded and then refused.
    Refused,
    /// A record that passed.
    Line(Box<Line>),
}

/// What a record is, before it is a line.
struct Dated {
    at: i64,
    error: u64,
}

impl Opened {
    /// Opens `run` of `log` and finds the stretch of each of its lanes that lies in the window.
    ///
    /// # Errors
    ///
    /// Why nothing of the run could be read, as text.
    fn new(asked: &Asked<'_>, log: &Log, run: &RunAt) -> Result<Self, String> {
        let open = asked.opens.run(run.id, &run.pieces).map_err(|e| causes(&e))?;
        if let Some(why) = &open.unfit {
            return Err(why.clone());
        }
        let passing = open
            .sites
            .iter()
            .filter(|def| asked.filter.callsite(def))
            .map(|def| def.id.get())
            .collect();
        let mut opened = Self {
            place: Place {
                host: asked.host.to_owned(),
                unit: log.unit.clone(),
                source: SourceKind::Run,
                run: run_text(&run.id),
            },
            run: Arc::clone(&open.run),
            names: Arc::clone(&open.names),
            sites: Arc::clone(&open.sites),
            passing,
            clocks: Arc::clone(&open.clocks),
            cursors: Vec::new(),
            faults: Faults::default(),
        };
        opened.note_chain(run.end);
        opened.enter(asked.scan.window);
        Ok(opened)
    }

    /// Notes what the run's files lack as a whole.
    ///
    /// Every track whose live log was dropped counts, not only the lanes: definitions and maps are in tracks too.
    fn note_chain(&mut self, end: RunEnd) {
        let chain = &self.run.chain;
        for damage in chain.damage() {
            self.faults.note(Fault::Damaged, || {
                let len = Bytes::<u64>::new(damage.len);
                format!("{len} at {} of file {}", damage.offset, damage.source)
            });
        }
        for (_, error) in chain.unread() {
            self.faults.note(Fault::Unopened, || causes(error));
        }
        // A finished run sealed all it logged: a live log dropped before that lost nothing
        if end != RunEnd::Finished {
            for track in chain.log().damaged() {
                self.faults.note(Fault::Unlogged, || format!("track {track}"));
            }
        }
    }

    /// Whether no record can pass, known from the callsites alone: every one of them is there and refused.
    fn is_refused(&self) -> bool {
        self.passing.is_empty() && self.sites.whole() && self.faults.found.is_empty()
    }

    /// Makes a cursor for each stretch of a lane in `window`.
    fn enter(&mut self, window: Window) {
        let Some(target) = TickSpan::new(Tick(window.from.0), Tick(window.to.0)) else {
            return;
        };
        if self.is_refused() {
            return;
        }
        let mut lanes: Vec<(usize, &Lane)> = self.run.lanes.iter().enumerate().collect();
        // A span comes before what is nested in it when both start at one tick
        lanes.sort_by_key(|(index, lane)| (lane.asynchronous, lane.depth, *index));
        for (index, lane) in lanes {
            let Some(stretches) = self.clocks.sources(lane.clock, target) else {
                self.faults.note(Fault::Undated, String::new);
                continue;
            };
            for stretch in stretches {
                match self.ordinals(lane, stretch) {
                    Ok(todo) if todo.is_empty() => {}
                    Ok(todo) => self.cursors.push(Cursor {
                        lane: LaneNo(index),
                        todo,
                        batch: VecDeque::new(),
                        batch_records: BATCH_FIRST,
                    }),
                    Err(error) => self.faults.note(Fault::Damaged, || causes(&error)),
                }
            }
        }
    }

    /// The numbers of the records of `lane` that start in `stretch`. A damaged chunk at an edge is taken whole, so
    /// that reading it says so.
    fn ordinals(&self, lane: &Lane, stretch: TickSpan) -> Result<Range<u64>, StoreError> {
        let reads = self.run.chain.event_reads(lane.track)?;
        let edge = |at: Tick, damaged: fn(Range<u64>) -> u64| match reads.lower_bound(at.0) {
            Err(error) => chunk_of(&error).map(damaged).ok_or(error),
            Ok(ordinal) => Ok(ordinal),
        };
        Ok(edge(stretch.start(), |chunk| chunk.start)?..edge(stretch.end(), |chunk| chunk.end)?)
    }

    /// Whether every record in the window was handed out.
    fn is_done(&self) -> bool {
        self.cursors
            .iter()
            .all(|cursor| cursor.todo.is_empty() && cursor.batch.is_empty())
    }

    /// Takes the next record of cursor `no`.
    fn take(&mut self, no: CursorNo) -> Option<Looked> {
        self.cursors.get_mut(no.0)?.batch.pop_front()
    }

    /// The time of the next record of cursor `no`, read when no batch holds it; `None` at the lane's end. It is
    /// never before `after` in the scan's order.
    fn head(&mut self, no: CursorNo, asked: &Asked<'_>, after: Option<i64>) -> Option<i64> {
        while self.cursors.get(no.0)?.batch.is_empty() {
            if self.cursors.get(no.0)?.todo.is_empty() {
                return None;
            }
            self.fill(no, asked);
        }
        let at = self.cursors.get(no.0)?.batch.front()?.at;
        Some(match after {
            Some(after) if asked.newest() => at.min(after),
            Some(after) => at.max(after),
            None => at,
        })
    }

    /// Reads the next batch of cursor `no`.
    fn fill(&mut self, no: CursorNo, asked: &Asked<'_>) {
        let Some(cursor) = self.cursors.get_mut(no.0) else {
            return;
        };
        let mut look = Look {
            place: &self.place,
            names: &self.names,
            sites: &self.sites,
            passing: &self.passing,
            clocks: &self.clocks,
            nest: Nest::new(&self.run, &self.names),
            faults: &mut self.faults,
            asked,
        };
        let Some(lane) = self.run.lanes.get(cursor.lane.0) else {
            cursor.todo = 0..0;
            return;
        };
        let reads = match self.run.chain.event_reads(lane.track) {
            Ok(reads) => reads,
            Err(error) => {
                look.faults.note(Fault::Damaged, || causes(&error));
                cursor.todo = 0..0;
                return;
            }
        };
        let items = reads.iter_items(cursor.todo.clone());
        let mut items: Box<dyn Iterator<Item = Result<EventItem, StoreError>> + '_> = if asked.newest() {
            Box::new(items.rev())
        } else {
            Box::new(items)
        };
        // The records refused since the last one kept, and the start of the last of them
        let mut refused = Count::new(0);
        let mut last = None;
        for _ in 0..cursor.batch_records.get() {
            match items.next() {
                None => {
                    cursor.todo = 0..0;
                    break;
                }
                Some(Err(error)) => {
                    look.faults.note(Fault::Damaged, || causes(&error));
                    cursor.skip(chunk_of(&error), asked.newest());
                    break;
                }
                Some(Ok(item)) => {
                    let ordinal = item.ordinal;
                    let next = ordinal.saturating_add(1);
                    cursor.skip(Some(ordinal..next), asked.newest());
                    let records = refused.saturating_add(Count::new(1));
                    if let Some((at, met)) = look.at(cursor.lane, lane, &item) {
                        cursor.batch.push_back(Looked { at, met, records });
                        refused = Count::new(0);
                        last = None;
                    } else {
                        refused = records;
                        last = Some(item.start);
                    }
                }
            }
        }
        // They count against the scan's limit, and the merge goes on to the other lanes before it reads on here. One
        // without a time counts at once
        if let Some(start) = last {
            let mapped = look.clocks.align(At::new(lane.clock, Tick(start))).ok();
            let at_once = if asked.newest() { i64::MAX } else { i64::MIN };
            cursor.batch.push_back(Looked {
                at: mapped.map_or(at_once, |mapped| mapped.at.tick.0),
                met: Met::Passed,
                records: refused,
            });
        }
        cursor.batch_records = cursor.batch_records.saturating_mul(2).min(BATCH_MAX);
    }

    /// What of the run could not be read.
    fn gaps(self, host: &str) -> Vec<Gap> {
        let what = format!("run {} of {}", self.place.run, self.place.unit);
        let mut gaps = self.faults.gaps(host, &what);
        gaps.extend(self.sites.cut(&what));
        gaps
    }
}

impl Cursor {
    /// Leaves out `records`, the next ones to read, and those before them; without them, the rest of the lane.
    fn skip(&mut self, records: Option<Range<u64>>, newest: bool) {
        let before = self.todo.clone();
        match records {
            Some(records) if newest => self.todo.end = records.start.max(before.start),
            Some(records) => self.todo.start = records.end.min(before.end),
            None => self.todo = 0..0,
        }
        // Records that are not the next ones would be read again and again
        if self.todo.end > before.end || self.todo.start < before.start || self.todo == before {
            self.todo = 0..0;
        }
    }
}

/// The records of the damaged chunk `error` names.
fn chunk_of(error: &StoreError) -> Option<Range<u64>> {
    match error {
        StoreError::Damaged(damage) => damage.ordinals.map(|chunk| chunk.first..chunk.past),
        _ => None,
    }
}

/// Looks at the records of one batch.
struct Look<'r, 'q> {
    place: &'r Place,
    names: &'r [String],
    sites: &'r Sites,
    passing: &'r BTreeSet<u32>,
    clocks: &'r Clocks,
    nest: Nest<'r, ProjectPieces>,
    faults: &'r mut Faults,
    asked: &'r Asked<'q>,
}

/// The trace a record belongs to and the span it lies in.
#[derive(Default)]
struct Kin {
    ids: scan::Ids,
    trace: Option<SpanTrace>,
    parent: Option<SpanId>,
}

/// Whether `message` tells nothing the lines of a callsite share: it is empty, or one field and no text, as in the
/// `{message}` of a bridge's formatted lines.
fn says_no_kind(message: &str) -> bool {
    pieces(message).all(|piece| matches!(piece, Piece::Field(_)))
}

impl Look<'_, '_> {
    /// What `item` of `lane`, lane `no` of the run, is; `None` when it was refused before its arguments were
    /// decoded.
    fn at(&mut self, no: LaneNo, lane: &Lane, item: &EventItem) -> Option<(i64, Met)> {
        let (opener, mark) = match scan::opened(lane, &item.payload) {
            Ok(opened) => opened,
            Err(error) => {
                self.faults.note(Fault::Undecoded, || format!("{error:?}"));
                return None;
            }
        };
        let def = self.sites.get(mark.callsite);
        if def.is_some() && !self.passing.contains(&mark.callsite.get()) {
            return None;
        }
        let dated = self.date(lane, item.start)?;
        if !self.asked.scan.window.holds(Utc(dated.at)) {
            return None;
        }
        let Some(def) = def else {
            self.faults
                .note(Fault::Undefined, || format!("callsite {}", mark.callsite.get()));
            return None;
        };
        let told = sites::told(def, mark.args.as_slice(), self.asked.scan.sight);
        if !told.whole {
            self.faults
                .note(Fault::Undecoded, || format!("arguments of callsite {}", def.name));
        }
        let mut line = Line {
            at: Utc(dated.at),
            error: Some(Nanos::new(dated.error)),
            place: self.place.clone(),
            level: def.level,
            target: def.target.clone(),
            kind: if says_no_kind(&def.message) {
                &def.name
            } else {
                &def.message
            }
            .clone(),
            message: told.message,
            fields: told.fields,
            thread: String::new(),
            trace: None,
            span: None,
            parent: None,
            elapsed: (def.kind == MarkKind::Span).then(|| Nanos::new(item.end.abs_diff(item.start))),
            repeats: None,
        };
        if !self.asked.filter.values(&line) {
            return Some((dated.at, Met::Refused));
        }
        let nested = Nested {
            lane: no,
            ordinal: item.ordinal,
            times: (item.start, item.end),
            seq: mark.seq,
            opener,
        };
        let kin = self.kin(lane, &nested, mark.trace);
        line.trace = kin.trace.map(|trace| trace.trace_id);
        if !self.asked.filter.trace(line.trace) {
            return Some((dated.at, Met::Refused));
        }
        line.span = kin.ids.span;
        line.parent = kin.parent;
        // The lane of an async span names no thread
        let name = self.names.get(no.0).filter(|_| !lane.asynchronous);
        line.thread = scan::thread_label(name.map_or("", String::as_str), kin.ids.thread);
        Some((dated.at, Met::Line(Box::new(line))))
    }

    /// Tick `start` of `lane` on UTC.
    fn date(&mut self, lane: &Lane, start: i64) -> Option<Dated> {
        let mapped = self.clocks.align(At::new(lane.clock, Tick(start))).ok();
        if mapped.is_none() {
            self.faults.note(Fault::Undated, String::new);
        }
        mapped.map(|mapped| Dated {
            at: mapped.at.tick.0,
            error: mapped.error,
        })
    }

    /// The ids of `mark` of `lane`, the span around it, and its trace: `own`, else that of the nearest span around it
    /// that names one.
    fn kin(&mut self, lane: &Lane, mark: &Nested, own: Option<SpanTrace>) -> Kin {
        let mut kin = Kin {
            trace: own,
            parent: own.and_then(|trace| trace.parent),
            ..Kin::default()
        };
        if let Err(error) = self.find_kin(lane, mark, &mut kin) {
            self.faults.note(Fault::Unplaced, || causes(&error));
        }
        kin
    }

    /// Fills what `kin` lacks, as far as the lanes around `mark` can be read.
    fn find_kin(&mut self, lane: &Lane, mark: &Nested, kin: &mut Kin) -> Result<(), StoreError> {
        kin.ids = self.nest.ids(mark)?;
        // An async span lies in no span
        let depth = if lane.asynchronous { 0 } else { lane.depth };
        for outer in (0..depth).rev() {
            let nearest = outer.saturating_add(1) == depth;
            if kin.trace.is_some() && (kin.parent.is_some() || !nearest) {
                break;
            }
            let Some(around) = self.nest.around(mark, kin.ids.thread, outer)? else {
                continue;
            };
            if nearest && kin.parent.is_none() {
                kin.parent = around.ids.span;
            }
            kin.trace = kin.trace.or(around.trace);
        }
        Ok(())
    }
}

/// Why a part of a run is missing from its lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fault {
    /// A stretch of a file does not read.
    Damaged,
    /// A piece of the run does not open.
    Unopened,
    /// The newest records of a track were dropped from its live log.
    Unlogged,
    /// A record or its arguments do not decode.
    Undecoded,
    /// A record names a callsite the run does not define.
    Undefined,
    /// The spans around a record could not be read.
    Unplaced,
    /// No map puts a time on UTC.
    Undated,
}

impl Fault {
    const fn text(self) -> &'static str {
        match self {
            Self::Damaged => "damaged stretches",
            Self::Unopened => "pieces that do not open",
            Self::Unlogged => "tracks without their newest records",
            Self::Undecoded => "records that do not decode",
            Self::Undefined => "records of a callsite without a definition",
            Self::Unplaced => "records whose trace could not be looked up",
            Self::Undated => "times that no map puts on UTC",
        }
    }
}

/// The faults of a run: how often each was met, and why the first time. None holds a value of a record.
#[derive(Debug, Default)]
struct Faults {
    found: BTreeMap<Fault, (Count<units::Event, u64>, String)>,
}

impl Faults {
    fn note(&mut self, fault: Fault, why: impl FnOnce() -> String) {
        let (count, _) = self.found.entry(fault).or_insert_with(|| (Count::new(0), why()));
        *count = count.saturating_add(Count::new(1));
    }

    /// A gap for each fault of `what`, a run of the PC named `host`.
    fn gaps(self, host: &str, what: &str) -> Vec<Gap> {
        let gap = |(fault, (count, why)): (Fault, (Count<units::Event, u64>, String))| match fault {
            Fault::Undated => Gap::Clock {
                host: host.to_owned(),
                error: None,
            },
            _ => Gap::Unreadable {
                what: what.to_owned(),
                why: format!("{}: {}, the first: {why}", fault.text(), count.get()),
            },
        };
        self.found.into_iter().map(gap).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use eventfull_core::RunId;
    use exact_units::Count;
    use logweaver_answer::Gap;

    use super::{Cursor, Fault, Faults, LaneNo, run_text, says_no_kind};

    #[test]
    fn a_message_of_one_field_names_no_kind() {
        assert!(says_no_kind(""));
        assert!(says_no_kind("{message}"));
        assert!(!says_no_kind("copied file {file}"));
        assert!(!says_no_kind("queue full"));
    }

    fn cursor(todo: std::ops::Range<u64>) -> Cursor {
        Cursor {
            lane: LaneNo(0),
            todo,
            batch: VecDeque::new(),
            batch_records: Count::new(1),
        }
    }

    /// What is left of records 10 to 20 after `records` are left out.
    fn left(records: Option<std::ops::Range<u64>>, newest: bool) -> std::ops::Range<u64> {
        let mut cursor = cursor(10..20);
        cursor.skip(records, newest);
        cursor.todo
    }

    #[test]
    fn a_run_id_is_text_of_one_length() {
        let id = RunId {
            record: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 255],
            nonce: 1,
        };
        assert_eq!(run_text(&id), "000102030405060708090a0b0c0d0eff-0000000000000001");
    }

    #[test]
    fn a_cursor_goes_on_past_a_damaged_chunk() {
        assert_eq!(left(Some(12..15), false), 15..20, "from the oldest");
        assert_eq!(left(Some(12..15), true), 10..12, "from the newest");
        assert!(left(Some(15..30), false).is_empty(), "a chunk past the window's end");
        assert!(left(Some(5..15), true).is_empty(), "a chunk before its start");
    }

    #[test]
    fn a_cursor_that_makes_no_progress_ends() {
        assert!(left(Some(2..10), false).is_empty(), "a chunk before what is left");
        assert!(left(Some(20..25), true).is_empty(), "a chunk after it");
        assert!(left(None, false).is_empty(), "damage that names no records");
    }

    #[test]
    fn faults_of_one_kind_are_one_gap() {
        let mut faults = Faults::default();
        faults.note(Fault::Undecoded, || "first".to_owned());
        faults.note(Fault::Undecoded, || "second".to_owned());
        faults.note(Fault::Undated, String::new);
        let unreadable = Gap::Unreadable {
            what: "run 1 of mailer".to_owned(),
            why: "records that do not decode: 2, the first: first".to_owned(),
        };
        let clock = Gap::Clock {
            host: "north".to_owned(),
            error: None,
        };
        assert_eq!(faults.gaps("north", "run 1 of mailer"), [unreadable, clock]);
    }
}
