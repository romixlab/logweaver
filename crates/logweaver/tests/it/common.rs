//! Runs to write into and their reading.

use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_store::{
    ChainReader, EventItem, MemoryBound, MemoryChain, ProjectOptions, ReadMode, RunFile, RunOptions,
};
use logweaver::{Settings, Writer};
use logweaver_core::{CallsiteDefOwned, Loss, MarkItemOwned};
use shrink_wrap::prelude::*;
use ww_tape::TrackDefOwned;
use ww_version::{FullVersionOwned, VersionOwned};

pub fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "logweaver-test".into(),
            version: FullVersionOwned::new("logweaver".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
    }
}

/// No sync, nonce 0, a fixed wall time; the bundle of `logweaver_core` embedded.
pub fn options() -> RunOptions {
    logweaver::run_options(RunOptions {
        nonce: 0,
        lineage: None,
        sync: ww_tape::SyncPolicy::None,
        wall: eventfull_store::WallClock::Fixed(0),
        ..RunOptions::live()
    })
}

/// A writer into a run in memory.
pub fn memory_writer(settings: Settings) -> Writer {
    let run = RunFile::memory(
        ProjectOptions::deterministic(),
        MemoryBound::default(),
        &record(),
        options(),
    )
    .unwrap();
    Writer::new(run, settings).unwrap()
}

/// Finishes `writer` and reads its run in memory.
pub fn finish(writer: Writer) -> Read {
    let run = writer.finish().unwrap();
    let r = ChainReader::open_as(run.memory_chain().unwrap(), ReadMode::Prefix, run.owner()).unwrap();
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

    pub fn items(&self, track: TrackId) -> Vec<EventItem> {
        self.r.items(track, None).unwrap().items
    }

    pub fn callsites(&self) -> Vec<CallsiteDefOwned> {
        let items = self.labelled(logweaver::tracks::CALLSITES);
        items
            .iter()
            .map(|i| CallsiteDefOwned::from_ww_bytes_owned(&i.payload).unwrap())
            .collect()
    }

    pub fn losses(&self) -> Vec<Loss> {
        let items = self.labelled(logweaver::tracks::LOSSES);
        items.iter().map(|i| Loss::from_ww_bytes(&i.payload).unwrap()).collect()
    }

    /// The lanes: each one's thread and depth dimensions, its items' times and their `MarkItem`s.
    pub fn lanes(&self) -> Vec<Lane> {
        let lanes = self
            .tracks()
            .into_iter()
            .filter(|(_, d)| dimension(d, logweaver::tracks::THREAD).is_some());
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
