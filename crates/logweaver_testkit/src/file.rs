//! A run written into a project file, read back after its writer ended: its state, its record and its tracks' items.

use std::path::Path;

use eventfull_core::{RunRecordOwned, RunState};
use eventfull_store::{EventItem, ProjectFile, ReadMode, RunReader, Store, StoreError, StoreOptions};
use ww_tape::TrackDefOwned;

/// One track of a run as read: its definition and its items.
#[derive(Debug)]
pub struct Track {
    /// Its definition.
    pub def: TrackDefOwned,
    /// Its items, sealed ones only.
    pub items: Vec<EventItem>,
}

/// A run of a project file as read back.
#[derive(Debug)]
pub struct FileRun {
    /// Its state in the project: closed, aborted, recovered.
    pub state: RunState,
    /// Its record: the producer and its version.
    pub record: RunRecordOwned,
    /// Its tracks in the project file, with their items.
    pub tracks: Vec<Track>,
}

impl FileRun {
    /// The items of the tracks labelled `label`.
    pub fn labelled(&self, label: &str) -> impl Iterator<Item = &EventItem> {
        let tracks = self.tracks.iter().filter(move |t| t.def.label == label);
        tracks.flat_map(|t| &t.items)
    }

    /// The items of the tracks with a dimension named `name`, track by track.
    pub fn with_dimension(&self, name: &str) -> impl Iterator<Item = &EventItem> {
        let tracks = self
            .tracks
            .iter()
            .filter(move |t| t.def.dimensions.iter().any(|d| d.name == name));
        tracks.flat_map(|t| &t.items)
    }
}

/// Reads the first run of the project file at `path`; `None` when it holds no run.
pub fn read_file(path: &Path) -> Result<Option<FileRun>, StoreError> {
    let project = ProjectFile::read_state(path)?;
    let Some((&id, state)) = project.runs.iter().next() else {
        return Ok(None);
    };
    let record = Store::open(path, StoreOptions::deterministic())?.run_record(id)?;
    let r = RunReader::open(path, id, ReadMode::Prefix)?;
    let mut tracks = Vec::new();
    for (track, def) in r.events.tracks() {
        if let Some(def) = def {
            let items = r.events.items(track, None)?.items;
            tracks.push(Track {
                def: def.clone(),
                items,
            });
        }
    }
    Ok(Some(FileRun {
        state: state.clone(),
        record,
        tracks,
    }))
}
