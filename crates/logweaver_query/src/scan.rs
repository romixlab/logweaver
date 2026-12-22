//! A walk over the marks of every lane of runs read together.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use eventfull_core::TrackId;
use eventfull_store::{PieceSources, Placed, Relations, StoreError};
use eventfull_time::Tick;
use logweaver::tracks;
use logweaver_core::{AsyncMarkItem, MarkItem};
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
    if lane.asynchronous {
        Ok(AsyncMarkItem::from_ww_bytes(payload)?.mark)
    } else {
        MarkItem::from_ww_bytes(payload)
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
    let name = thread_name(run, lane);
    if name.is_empty() || tracks::is_shared(&name) {
        format!("thread {}", mark.id.thread.get())
    } else {
        name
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
