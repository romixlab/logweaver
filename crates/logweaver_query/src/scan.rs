//! A walk over the marks of every lane of runs read together.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use eventfull_core::TrackId;
use eventfull_store::{EventReads, PieceSources, Placed, Relations, StoreError};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Seq, units};
use logweaver::tracks;
use logweaver_core::{AsyncMarkItem, MarkItem, SpanId, SpanTrace, ThreadId};
use shrink_wrap::prelude::*;

use crate::join::{JoinError, Lane, Mark, Run, Runs};

/// A mark met on the walk, borrowed from its lane's item.
pub(crate) struct Seen<'a> {
    /// The place of its run among the runs.
    pub(crate) run: usize,
    /// Its lane.
    pub(crate) lane: &'a Lane,
    /// Its number in its lane.
    pub(crate) ordinal: u64,
    /// Its start on its lane's clock.
    pub(crate) start: Tick,
    /// Its end on its lane's clock.
    pub(crate) end: Tick,
    /// The mark.
    pub(crate) item: MarkItem<'a>,
}

impl Seen<'_> {
    /// Where it lies.
    pub(crate) fn place(&self) -> Place {
        (self.run, *self.lane, self.ordinal)
    }

    /// Its length, 0 for an instant: ticks of a host clock are nanoseconds.
    pub(crate) fn length(&self) -> u64 {
        self.end.0.abs_diff(self.start.0)
    }
}

/// Where a mark lies: its run, its lane, its number in the lane.
pub(crate) type Place = (usize, Lane, u64);

/// Calls `each` with every mark of every lane of `runs`, by run, lane and number.
pub(crate) fn each_mark<P, E>(runs: &Runs<P>, mut each: impl FnMut(Seen<'_>) -> Result<(), E>) -> Result<(), E>
where
    P: PieceSources + Sync,
    E: From<StoreError> + From<shrink_wrap::Error>,
{
    for (index, run) in runs.runs.iter().enumerate() {
        for lane in &run.lanes {
            let reads = run.chain.event_reads(lane.track)?;
            for item in reads.iter_items(reads.lower_bound(i64::MIN)?..reads.end_ordinal()) {
                let item = item?;
                each(Seen {
                    run: index,
                    lane,
                    ordinal: item.ordinal,
                    start: Tick(item.start),
                    end: Tick(item.end),
                    item: decode(lane, &item.payload)?,
                })?;
            }
        }
    }
    Ok(())
}

/// The mark an item of `lane` holds in `payload`.
pub(crate) fn decode<'a>(lane: &Lane, payload: &'a [u8]) -> Result<MarkItem<'a>, shrink_wrap::Error> {
    Ok(opened(lane, payload)?.1)
}

/// The mark an item of `lane` holds in `payload`, after the thread that opened it when it is an async span.
pub(crate) fn opened<'a>(
    lane: &Lane,
    payload: &'a [u8],
) -> Result<(Option<ThreadId>, MarkItem<'a>), shrink_wrap::Error> {
    if lane.asynchronous {
        let item = AsyncMarkItem::from_ww_bytes(payload)?;
        Ok((Some(item.thread), item.mark))
    } else {
        Ok((None, MarkItem::from_ww_bytes(payload)?))
    }
}

/// The name of the thread of `lane` of `run`, as its definition gives it: [`tracks::ASYNC`] for a lane of async spans,
/// empty when the definition is gone.
pub(crate) fn thread_name<P: PieceSources>(run: &Run<P>, lane: &Lane) -> String {
    let def = run.chain.described().track_by_id(lane.track);
    let thread = def.and_then(|d| d.dimensions.iter().find(|d| d.name == tracks::THREAD));
    thread.map(|d| d.value.clone()).unwrap_or_default()
}

/// The name of `mark`'s thread, which `lane` of `run` holds: the lane's, or `thread N` where the lane's is shared by
/// threads without one ([`tracks::SHARED`]) or gone.
pub(crate) fn thread_of<P: PieceSources>(run: &Run<P>, lane: &Lane, mark: &Mark) -> String {
    thread_label(&thread_name(run, lane), Some(mark.id.thread))
}

/// The name of thread `thread` on a lane whose thread is named `lane`: `thread N` where that name is shared or gone.
/// Empty when neither says which thread it is.
pub(crate) fn thread_label(lane: &str, thread: Option<ThreadId>) -> String {
    let own = !lane.is_empty() && !tracks::is_shared(lane);
    match thread {
        _ if own => lane.to_owned(),
        Some(thread) => format!("thread {}", thread.get()),
        None => String::new(),
    }
}

/// Reads marks by place, each lane's relations read once.
pub(crate) struct Reader<'a, P: PieceSources> {
    pub(crate) runs: &'a Runs<P>,
    /// The relations of each lane read, by run and lane.
    relations: BTreeMap<(usize, TrackId), Relations<'a>>,
}

impl<'a, P: PieceSources + Sync> Reader<'a, P> {
    pub(crate) fn new(runs: &'a Runs<P>) -> Self {
        Self {
            runs,
            relations: BTreeMap::new(),
        }
    }

    /// The mark at `place`, which a walk over these runs met.
    pub(crate) fn read(&mut self, (index, lane, ordinal): Place) -> Result<Mark, JoinError> {
        let runs = self.runs;
        let gone = JoinError::Gone {
            track: lane.track,
            ordinal,
        };
        let run = runs.runs.get(index).ok_or(gone)?;
        let relations = match self.relations.entry((index, lane.track)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(Relations::of_chain(&run.chain, None, lane.track)?),
        };
        run.read((index, &lane), relations, Placed::Run(ordinal))
    }
}

/// The place of a lane among those of its run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LaneNo(pub(crate) usize);

/// A mark of one run, as much as finding the spans around it takes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Nested {
    /// Its lane.
    pub(crate) lane: LaneNo,
    /// Its number in its lane.
    pub(crate) ordinal: u64,
    /// Its start and end on its lane's clock.
    pub(crate) times: (i64, i64),
    /// Its number on its thread.
    pub(crate) seq: Seq<units::Event, u64>,
    /// The thread that opened it, when its item says so.
    pub(crate) opener: Option<ThreadId>,
}

/// The ids of a mark; `None` in a run written before span ids were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Ids {
    pub(crate) span: Option<SpanId>,
    pub(crate) thread: Option<ThreadId>,
}

/// A span that lies around marks.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Around {
    /// Its start and end on its lane's clock.
    times: (i64, i64),
    pub(crate) ids: Ids,
    /// The trace it names itself.
    pub(crate) trace: Option<SpanTrace>,
}

/// Finds the spans around the marks of one run, each lane opened once.
pub(crate) struct Nest<'r, P: PieceSources> {
    run: &'r Run<P>,
    /// The name of each lane's thread.
    names: &'r [String],
    opened: BTreeMap<LaneNo, (EventReads<'r>, Relations<'r>)>,
    /// The span found last in each lane: marks that follow each other are mostly in one.
    latest: BTreeMap<LaneNo, Around>,
}

impl<'r, P: PieceSources + Sync> Nest<'r, P> {
    /// Over the lanes of `run`, whose threads are named `names`.
    pub(crate) fn new(run: &'r Run<P>, names: &'r [String]) -> Self {
        Self {
            run,
            names,
            opened: BTreeMap::new(),
            latest: BTreeMap::new(),
        }
    }

    /// The ids of `mark`.
    pub(crate) fn ids(&mut self, mark: &Nested) -> Result<Ids, StoreError> {
        let run = self.run;
        let Some((_, relations)) = self.lane(mark.lane)? else {
            return Ok(Ids::default());
        };
        ids_of(run, relations, mark)
    }

    /// The span at `depth` of `thread` around `mark`; `None` when none is recorded there.
    pub(crate) fn around(
        &mut self,
        mark: &Nested,
        thread: Option<ThreadId>,
        depth: u16,
    ) -> Result<Option<Around>, StoreError> {
        let run = self.run;
        let name = self.names.get(mark.lane.0);
        let mut lanes = run.lanes.iter().zip(self.names).enumerate();
        let outer = lanes.find(|(_, (lane, of))| !lane.asynchronous && lane.depth == depth && Some(*of) == name);
        let Some((index, (lane, _))) = outer else {
            return Ok(None);
        };
        let no = LaneNo(index);
        let (start, end) = mark.times;
        if let Some(latest) = self.latest.get(&no)
            && latest.ids.thread == thread
            && latest.times.0 <= start
            && end <= latest.times.1
            && start < latest.times.1
        {
            return Ok(Some(*latest));
        }
        let (Some(span), Some((reads, relations))) = (TickSpan::new(Tick(start), Tick(end)), self.lane(no)?) else {
            return Ok(None);
        };
        let Some(ordinal) = reads.enclosing(span)? else {
            return Ok(None);
        };
        let Some(item) = reads.get(ordinal)? else {
            return Ok(None);
        };
        // A mark that does not decode is named by the scan of its own lane
        let Ok((opener, found)) = opened(lane, &item.payload) else {
            return Ok(None);
        };
        let outer = Nested {
            lane: no,
            ordinal,
            times: (item.start, item.end),
            seq: found.seq,
            opener,
        };
        let around = Around {
            times: outer.times,
            ids: ids_of(run, relations, &outer)?,
            trace: found.trace,
        };
        // The lane holds the marks of earlier and later threads too
        if around.ids.thread != thread {
            return Ok(None);
        }
        self.latest.insert(no, around);
        Ok(Some(around))
    }

    /// Lane `no`, opened.
    fn lane(&mut self, no: LaneNo) -> Result<Option<&(EventReads<'r>, Relations<'r>)>, StoreError> {
        let run = self.run;
        let Some(lane) = run.lanes.get(no.0) else {
            return Ok(None);
        };
        Ok(Some(match self.opened.entry(no) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let relations = Relations::of_chain(&run.chain, None, lane.track)?;
                e.insert((run.chain.event_reads(lane.track)?, relations))
            }
        }))
    }
}

/// The ids of `mark`, whose lane has `relations`: its span id as saved, and the thread the run's key reads from it.
fn ids_of<P: PieceSources>(run: &Run<P>, relations: &Relations<'_>, mark: &Nested) -> Result<Ids, StoreError> {
    let at = Placed::Run(mark.ordinal);
    let value = match (relations.relation(tracks::TRACE_SPAN), relations.name(at)) {
        (Some(relation), Some(name)) => relations.value(&name, relation)?,
        _ => None,
    };
    let unnamed = Ids {
        span: None,
        thread: mark.opener,
    };
    let Some(span) = value.map(|value| SpanId(value.to_be_bytes())) else {
        return Ok(unnamed);
    };
    let id = run
        .keys
        .iter()
        .filter_map(|key| key.mark_id(span))
        .find(|id| id.seq == mark.seq && mark.opener.is_none_or(|opener| opener == id.thread));
    Ok(id.map_or(unnamed, |id| Ids {
        span: Some(span),
        thread: Some(id.thread),
    }))
}
