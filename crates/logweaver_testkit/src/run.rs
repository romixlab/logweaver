//! Runs of an eventfull store to write into: deterministic, in memory.

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{MemoryBound, ProjectOptions, RunFile, RunOptions, StoreError, WallClock};
use ww_tape::SyncPolicy;
use ww_version::{FullVersionOwned, VersionOwned};

/// The record of a test's run: producer `logweaver-test`, no inputs.
pub fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "logweaver-test".into(),
            version: FullVersionOwned::new("logweaver".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: Vec::new(),
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

/// Options of a live run that writes the same bytes each time: nonce 0, no sync, a fixed wall time.
pub fn options() -> RunOptions {
    RunOptions {
        nonce: 0,
        lineage: None,
        sync: SyncPolicy::None,
        wall: WallClock::Fixed(0),
        ..RunOptions::live()
    }
}

/// A run in a deterministic memory project of `bound`, with `options`.
pub fn memory_run(bound: MemoryBound, options: RunOptions) -> Result<RunFile, StoreError> {
    RunFile::memory(ProjectOptions::deterministic(), bound, &record(), options)
}
