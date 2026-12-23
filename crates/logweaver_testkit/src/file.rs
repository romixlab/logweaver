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
    /// Its items, sealed ones only; a keyed state track's as the store keeps them, each a key and its value.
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
    /// The values in force at its end of each keyed state track, by label, in the order of their keys.
    pub keyed: Vec<(String, Vec<Vec<u8>>)>,
}

impl FileRun {
    /// The items of the tracks labelled `label`.
    pub fn labelled(&self, label: &str) -> impl Iterator<Item = &EventItem> {
        let tracks = self.tracks.iter().filter(move |t| t.def.label == label);
        tracks.flat_map(|t| &t.items)
    }

    /// The values in force at the run's end of the keyed state track labelled `label`, in the order of their keys.
    pub fn keyed(&self, label: &str) -> impl Iterator<Item = &[u8]> {
        let tracks = self.keyed.iter().filter(move |(l, _)| l == label);
        tracks.flat_map(|(_, values)| values.iter().map(Vec::as_slice))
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
    // the chain's tracks list only those with items: a keyed track's puts are not
    let mut keyed = Vec::new();
    for def in r.events.described().tracks.values() {
        if def.repeat == ww_tape::TrackRepeat::KEYED {
            keyed.push((def.label.clone(), crate::keyed::values(&r.events, &def.label)?.0));
        }
    }
    Ok(Some(FileRun {
        state: state.clone(),
        record,
        tracks,
        keyed,
    }))
}

/// Whether a file under `folder` holds the bytes `wanted`, as they are.
///
/// A test that expects false checks with a value it knows to be kept that the search finds one.
///
/// # Errors
///
/// When the folder or a file does not read.
pub fn folder_holds(folder: &Path, wanted: &[u8]) -> std::io::Result<bool> {
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            } else if std::fs::read(entry.path())?
                .windows(wanted.len())
                .any(|held| held == wanted)
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
