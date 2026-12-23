//! The other projects of a unit, which a trim counts with the one being written (CAP-36).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use eventfull_store::{ProjectFile, StoreError};
use exact_units::Bytes;
use jiff::Timestamp;
use ww_tape_fs::{FileSink, FsError, chain::piece_files};

use crate::files::Piece;
use crate::places::is_project;

/// A project of the unit that this writer does not write: known by the names, sizes and times of its files alone.
#[derive(Debug)]
pub(crate) struct Other {
    path: PathBuf,
    /// Its piece files, the oldest first.
    files: Vec<PathBuf>,
    /// When its newest file was last written.
    written: SystemTime,
    /// All of it as one piece.
    pub(crate) piece: Piece,
}

/// The projects beside `own` in its unit's folder, the longest unwritten first. None of their files is opened to list them.
pub(crate) fn others(own: &Path) -> Result<Vec<Other>, StoreError> {
    let Some(folder) = own.parent() else {
        return Ok(Vec::new());
    };
    let failed = |error| StoreError::Io {
        what: "list the unit's projects",
        path: folder.to_owned(),
        error,
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name();
        let beside = own.file_name() != Some(&name) && name.to_str().is_some_and(is_project);
        // a link's target is not the unit's to remove
        if beside && entry.file_type().map_err(failed)?.is_dir() {
            found.extend(other(entry.path())?);
        }
    }
    found.sort_by_key(|o| o.written);
    Ok(found)
}

/// The project at `path`; `None` when it holds no piece.
fn other(path: PathBuf) -> Result<Option<Other>, StoreError> {
    let mut files = Vec::new();
    let mut bytes = Bytes::new(0_u64);
    let mut times: Option<(SystemTime, SystemTime)> = None;
    for file in piece_files(&path).map_err(|e| StoreError::Read(Box::new(e)))? {
        let Some((len, at)) = size_and_time(&file.path)? else {
            continue;
        };
        bytes = bytes.saturating_add(len);
        times = Some(times.map_or((at, at), |(first, last)| (first.min(at), last.max(at))));
        files.push(file.path);
    }
    Ok(times.map(|(first, last)| Other {
        path,
        files,
        written: last,
        piece: Piece {
            bytes,
            wall_first: timestamp(first),
            wall_last: timestamp(last),
            host_began: None,
            host_closed: None,
        },
    }))
}

/// What became of a project that a trim let go.
#[derive(Debug)]
pub(crate) enum Removed {
    /// It went, with so many piece files: none while a process writes it, or when one wrote it since it was listed.
    Files(usize),
    /// It stays: this build cannot read it, so it cannot tell what would be lost.
    Unread(StoreError),
}

impl Other {
    /// The project's folder.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Removes the project, unless this build cannot read it (CAP-37).
    ///
    /// The oldest go first, so a removal cut short leaves a project that reads. The newest one's lock is held until
    /// the folder is gone: a start that opened the file before looks for the folder once it has the lock.
    pub(crate) fn remove(&self) -> Result<Removed, StoreError> {
        let Some(newest) = self.files.last() else {
            return Ok(Removed::Files(0));
        };
        let lock = match FileSink::reopen(newest) {
            Ok(Some(lock)) => lock,
            Ok(None) | Err(FsError::Locked(_)) => return Ok(Removed::Files(0)),
            Err(e) => return Ok(Removed::Unread(StoreError::Read(Box::new(e)))),
        };
        if size_and_time(newest)?.is_none_or(|(_, at)| at != self.written) {
            return Ok(Removed::Files(0));
        }
        if let Err(e) = ProjectFile::read_state(&self.path) {
            return Ok(Removed::Unread(e));
        }
        let mut removed = 0_usize;
        for file in &self.files {
            std::fs::remove_file(file).map_err(failed(file))?;
            removed = removed.saturating_add(1);
        }
        std::fs::remove_dir_all(&self.path).map_err(failed(&self.path))?;
        drop(lock);
        Ok(Removed::Files(removed))
    }
}

/// The error of removing `path`.
fn failed(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError {
    move |error| StoreError::Io {
        what: "remove an old project of the unit",
        path: path.to_owned(),
        error,
    }
}

/// The size of the file at `path` and when it was last written; `None` when it is gone.
fn size_and_time(path: &Path) -> Result<Option<(Bytes<u64>, SystemTime)>, StoreError> {
    let read = std::fs::metadata(path).and_then(|meta| Ok((Bytes::new(meta.len()), meta.modified()?)));
    match read {
        Ok(read) => Ok(Some(read)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StoreError::Io {
            what: "look at a piece file",
            path: path.to_owned(),
            error,
        }),
    }
}

/// `at` as a timestamp: clamped to the calendar's range.
fn timestamp(at: SystemTime) -> Timestamp {
    Timestamp::try_from(at).unwrap_or(Timestamp::MAX)
}
