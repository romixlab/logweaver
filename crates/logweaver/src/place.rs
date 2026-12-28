//! Where a [`Writer`](crate::Writer) writes: a run that holds its project alone, or a run of an open store.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use eventfull_store::{CloseAs, ProjectFile, Refused, RunClosed, RunFile, RunWriter, Store, StoreError, StoreWriter};

use crate::setup::FinishError;
use crate::setup::logging::keep_drop_failure;

mod sealed {
    /// Only this crate's runs are places: the writer relies on how each gives its project.
    pub trait Sealed {}
    impl Sealed for eventfull_store::RunFile {}
    impl Sealed for super::StoreRun {}
}

/// A run a [`Writer`](crate::Writer) writes into: a [`RunFile`], or a [`StoreRun`].
pub trait Place: sealed::Sealed + DerefMut<Target = RunWriter> {
    /// The project the run is in.
    fn project(&self) -> &ProjectFile;
}

impl Place for RunFile {
    fn project(&self) -> &ProjectFile {
        Self::project(self)
    }
}

impl Place for StoreRun {
    fn project(&self) -> &ProjectFile {
        self.store.project()
    }
}

/// A live run of an open store, for a [`Writer`](crate::Writer) that others read while it writes
/// ([`Writer::in_store`](crate::Writer::in_store)).
///
/// Dropped, it closes its run in the store: as closed, or as aborted while its thread panics or a track of it is still
/// held elsewhere. An error of that close is kept for [`take_drop_failure`](crate::take_drop_failure).
pub struct StoreRun {
    store: Arc<Store>,
    run: StoreWriter,
    closed: bool,
}

impl StoreRun {
    pub(crate) fn new(store: Arc<Store>, run: StoreWriter) -> Self {
        Self {
            store,
            run,
            closed: false,
        }
    }

    /// The store the run is in: its readers see what the writer sealed.
    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Closes the run as `how` says; the store stays open and reads it on.
    ///
    /// # Errors
    ///
    /// When a track fails to seal: the run is closed without what that track had not sealed. While a track of it is
    /// held elsewhere [`CloseAs::Closed`] is refused with [`Refused::TrackHeld`] and the run stays open.
    pub fn close(&mut self, how: CloseAs<'_>) -> Result<RunClosed, StoreError> {
        let closed = self.run.close(how);
        self.closed |= !matches!(closed, Err(StoreError::Refused(Refused::TrackHeld { .. })));
        closed
    }
}

impl Deref for StoreRun {
    type Target = RunWriter;

    fn deref(&self) -> &RunWriter {
        &self.run
    }
}

impl DerefMut for StoreRun {
    fn deref_mut(&mut self) -> &mut RunWriter {
        &mut self.run
    }
}

impl std::fmt::Debug for StoreRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoreRun")
            .field("id", &self.run.id())
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl Drop for StoreRun {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        let mut done = if std::thread::panicking() {
            self.close(CloseAs::Aborted {
                why: "the thread that held the writer panicked",
            })
        } else {
            self.close(CloseAs::Closed)
        };
        if !self.closed {
            done = self.close(CloseAs::Aborted {
                why: "the writer was dropped while a track of its run was held",
            });
        }
        if let Err(e) = done {
            keep_drop_failure(FinishError::Close(e));
        }
    }
}
