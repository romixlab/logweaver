//! Runs to write into and their reading.

use std::sync::{Arc, Mutex};

use eventfull_core::TrackId;
use eventfull_store::{ChainReader, EventItem, MemoryBound, MemoryChain, ReadMode, RunOptions};
use logweaver::files::{Now, NowSource, Tick, TimeZone, Timestamp};
use logweaver::{Settings, Writer};
use logweaver_core::{CallsiteDefOwned, LossOwned, MarkItemOwned};
use logweaver_testkit::file::FileRun;
use logweaver_testkit::run::{self, memory_run};
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;

/// The testkit's deterministic options, with the bundle of `logweaver_core` embedded.
pub fn options() -> RunOptions {
    logweaver::run_options(run::options())
}

/// A writer into a run in memory.
pub fn memory_writer(settings: Settings) -> Writer {
    let run = memory_run(MemoryBound::default(), options()).unwrap();
    Writer::new(run, settings).unwrap()
}

/// Finishes `writer` and reads its run in memory.
pub fn finish(writer: Writer) -> Read {
    let run = writer.finish().unwrap();
    let r = ChainReader::open_as(run.memory_chain().unwrap().unwrap(), ReadMode::Prefix, run.owner()).unwrap();
    run.close(eventfull_store::CloseAs::Closed).unwrap();
    Read { r }
}

/// A run's events as read back.
pub struct Read {
    pub r: ChainReader<MemoryChain>,
}

impl Read {
    /// Each track's id and definition.
    pub fn tracks(&self) -> Vec<(TrackId, TrackDefOwned)> {
        self.r
            .tracks()
            .filter_map(|(id, def)| Some((id, def?.clone())))
            .collect()
    }

    /// The items of the track labelled `label`: none when it has none, as a store lists only tracks with items.
    pub fn labelled(&self, label: &str) -> Vec<EventItem> {
        let track = self.tracks().into_iter().find(|(_, d)| d.label == label);
        track.map(|(id, _)| self.items(id)).unwrap_or_default()
    }

    /// The puts of the state track labelled `label`, as (tick, item): none when the run has no such track.
    pub fn puts(&self, label: &str) -> Vec<(i64, Vec<u8>)> {
        let described = self.r.described();
        let def = described.tracks.values().find(|d| d.label == label);
        def.map(|d| self.r.state_records(d.number.get()).unwrap())
            .unwrap_or_default()
    }

    pub fn items(&self, track: TrackId) -> Vec<EventItem> {
        let read = self.r.items(track, None).unwrap();
        assert_eq!(read.stopped, None, "every chunk reads");
        read.items
    }

    /// The callsite definitions in force at the run's end, by number.
    pub fn callsites(&self) -> Vec<CallsiteDefOwned> {
        let (values, whole) = logweaver_testkit::keyed::values(&self.r, logweaver::tracks::CALLSITES).unwrap();
        assert!(whole, "every callsite read");
        values
            .iter()
            .map(|v| CallsiteDefOwned::from_ww_bytes_owned(v).unwrap())
            .collect()
    }

    pub fn losses(&self) -> Vec<LossOwned> {
        let items = self.labelled(logweaver::tracks::LOSSES);
        items
            .iter()
            .map(|i| LossOwned::from_ww_bytes_owned(&i.payload).unwrap())
            .collect()
    }

    /// The threads' lanes, those of async spans left out: each one's thread and depth dimensions, its items' times and their `MarkItem`s.
    pub fn lanes(&self) -> Vec<Lane> {
        let lanes = self
            .tracks()
            .into_iter()
            .filter(|(_, d)| dimension(d, logweaver::tracks::THREAD).is_some_and(|t| t != logweaver::tracks::ASYNC));
        lanes
            .map(|(id, def)| Lane {
                thread: dimension(&def, logweaver::tracks::THREAD).unwrap(),
                depth: dimension(&def, logweaver::tracks::DEPTH).unwrap().parse().unwrap(),
                items: self
                    .items(id)
                    .into_iter()
                    .map(|i| (i.start, i.end, MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap()))
                    .collect(),
                def,
            })
            .collect()
    }
}

/// A lane as read.
#[derive(Debug)]
pub struct Lane {
    pub thread: String,
    pub depth: u16,
    pub items: Vec<(i64, i64, MarkItemOwned)>,
    pub def: TrackDefOwned,
}

pub fn dimension(def: &TrackDefOwned, name: &str) -> Option<String> {
    def.dimensions.iter().find(|d| d.name == name).map(|d| d.value.clone())
}

/// The callsite named `name` among `defs`.
pub fn named<'a>(defs: &'a [CallsiteDefOwned], name: &str) -> &'a CallsiteDefOwned {
    defs.iter().find(|d| d.name == name).unwrap()
}

/// The run of the project file at `path`, and the names of the callsites of its lanes' marks, lane by lane.
pub fn read_file(path: &std::path::Path) -> (FileRun, Vec<String>) {
    let run = logweaver_testkit::file::read_file(path).unwrap().unwrap();
    let defs: Vec<CallsiteDefOwned> = run
        .keyed(logweaver::tracks::CALLSITES)
        .map(|v| CallsiteDefOwned::from_ww_bytes_owned(v).unwrap())
        .collect();
    let marks = run
        .with_dimension(logweaver::tracks::THREAD)
        .map(|i| MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap().callsite)
        .map(|id| defs.iter().find(|d| d.id == id).unwrap().name.clone())
        .collect();
    (run, marks)
}

/// A clock a test sets: the time every decision of the writer is made at, and the wall time of its entries.
#[derive(Clone, Debug)]
pub struct TestNow(Arc<Mutex<Now>>);

impl TestNow {
    pub fn at(wall: &str) -> Self {
        Self(Arc::new(Mutex::new(now(wall, 0))))
    }

    /// Moves the clock to `wall`, the host clock `host_s` seconds after boot.
    pub fn set(&self, wall: &str, host_s: i64) {
        *self.0.lock().unwrap() = now(wall, host_s);
    }
}

impl eventfull_store::WallSource for TestNow {
    fn now(&self) -> eventfull_time::Tick {
        let ns = NowSource::now(self).wall.as_nanosecond();
        eventfull_time::Tick(i64::try_from(ns).unwrap())
    }
}

impl NowSource for TestNow {
    fn now(&self) -> Now {
        self.0.lock().unwrap().clone()
    }
}

pub fn now(wall: &str, host_s: i64) -> Now {
    Now {
        wall: wall.parse::<Timestamp>().unwrap(),
        host: Tick(host_s.saturating_mul(1_000_000_000)),
        zone: TimeZone::UTC,
    }
}
