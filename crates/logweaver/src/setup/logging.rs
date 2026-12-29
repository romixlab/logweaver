//! The guard of a setup's logging: it ends the drain thread and closes the run.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use eventfull_store::{CloseAs, RunClosed};
use exact_units::{Count, units};
use logweaver_marks::Draining;

use super::{FinishError, PassedOver, RunBefore, StartError};
use crate::privacy::Unmatched;
use crate::{TrimError, Trimmer, Writer};

/// Whether a guard lives. The marks' buffers and drains are the process's, so this module owns the one flag that
/// keeps a second writer from splitting the records with the first.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Guards and runs of a store whose drop met an error, since the process started.
static DROP_FAILURES: AtomicU64 = AtomicU64::new(0);

/// The first error such a drop met and nobody took yet: a drop cannot return it, and library code never prints.
static DROP_FAILURE: Mutex<Option<FinishError>> = Mutex::new(None);

/// The process's one claim to log: taken at a start, given back when its guard ends or the start fails.
#[derive(Debug)]
pub(super) struct Claim(());

impl Claim {
    pub(super) fn take() -> Result<Self, StartError> {
        RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self(()))
            .map_err(|_running| StartError::Running)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::Release);
    }
}

/// Logging into a run: the drain thread and the writer, until finished or dropped.
///
/// [`Self::finish`] stops the drain thread after a last drain, writes the losses, seals and closes the run, and
/// returns the first error met. A drop does the same and keeps that error for [`take_drop_failure`].
///
/// Records marked after the end stay in their threads' buffers until a next start drains them.
#[must_use = "dropping the guard ends the logging at once"]
#[derive(Debug)]
pub struct Logging {
    draining: Option<Draining<Writer>>,
    told: Told,
    _claim: Claim,
}

/// What the guard tells of its start and of its writer.
#[derive(Debug)]
pub(super) struct Told {
    pub(super) path: Option<PathBuf>,
    pub(super) before: Option<RunBefore>,
    pub(super) passed: Vec<PassedOver>,
    pub(super) trimmer: Option<Trimmer>,
    pub(super) unmatched: Unmatched,
}

impl Logging {
    pub(super) fn new(draining: Draining<Writer>, told: Told, claim: Claim) -> Self {
        Self {
            draining: Some(draining),
            told,
            _claim: claim,
        }
    }

    /// The project the run is written into: the first that no other process held and this build can go on in.
    pub fn path(&self) -> Option<&Path> {
        self.told.path.as_deref()
    }

    /// How the run before this one ended, so an application can say that it was killed; `None` for the first run, and
    /// when the keep rule removed the one before.
    ///
    /// The run before is the newest in the project the start took, or in the full one it went on from
    /// ([`Setup::runs_max`](super::Setup::runs_max)). Runs of other instances are not looked at.
    pub fn run_before(&self) -> Option<RunBefore> {
        self.told.before
    }

    /// The projects the start passed over for what they hold, in the order tried: none in most starts.
    ///
    /// Each is left as it is, and the log begins with a record `log.passed_over` for it: a warning when the project
    /// cannot be opened, else at the info level. The filter may leave these records out. The next start tries them
    /// again. Projects held by other processes are not among them.
    pub fn passed_over(&self) -> &[PassedOver] {
        &self.told.passed
    }

    /// The names of the [`Setup::privacy`](super::Setup::privacy) rules that matched no field yet, in order.
    ///
    /// Such a rule hides nothing: its name is misspelt, its field was renamed, or no call that has the field was
    /// recorded and drained yet. Ask late, such as before [`Self::finish`].
    pub fn unmatched_rules(&self) -> Vec<String> {
        self.told.unmatched.names()
    }

    /// Trims the project's oldest pieces that the keep rule lets go, at the next drain, and waits for it: how many
    /// went.
    ///
    /// # Errors
    ///
    /// When the store failed in the trim, or left files of the pieces it took off ([`TrimError::Left`]); either is
    /// counted in [`Self::trim_failures`] too.
    pub fn trim(&self) -> Result<usize, TrimError> {
        self.told.trimmer.as_ref().ok_or(TrimError::Stopped)?.trim()
    }

    /// Trims that failed since the start; the pieces each left are tried again at the next trim.
    pub fn trim_failures(&self) -> Count<units::Event, u64> {
        self.told.trimmer.as_ref().map_or(Count::new(0), Trimmer::failures)
    }

    /// Takes the first error of the writer's own trims, after its cuts and as it begins a project, if any not taken yet.
    pub fn take_trim_failure(&self) -> Option<TrimError> {
        self.told.trimmer.as_ref().and_then(Trimmer::take_failure)
    }

    /// Stops the drain thread after a last drain, then finishes and closes the run.
    ///
    /// # Errors
    ///
    /// The first error met: the drain thread's panic, a write that failed while the run was written, the writer's
    /// last seal, or the close.
    pub fn finish(mut self) -> Result<RunClosed, FinishError> {
        #[expect(
            clippy::unreachable,
            reason = "only finish, which takes the guard, and its drop take the draining out"
        )]
        let Some(draining) = self.draining.take() else {
            unreachable!("a guard holds its draining until finish or drop takes it")
        };
        end(draining)
    }
}

impl Drop for Logging {
    fn drop(&mut self) {
        if let Some(draining) = self.draining.take()
            && let Err(e) = end(draining)
        {
            keep_drop_failure(e);
        }
    }
}

/// Counts an error a drop met and keeps it when it is the first nobody took yet.
pub(crate) fn keep_drop_failure(e: FinishError) {
    DROP_FAILURES.fetch_add(1, Ordering::Relaxed);
    DROP_FAILURE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert(e);
}

/// Stops `draining` and closes its writer's run.
fn end(draining: Draining<Writer>) -> Result<RunClosed, FinishError> {
    match draining.stop() {
        Ok(writer) => close(writer),
        Err(panic) => Err(FinishError::Drain(panic_message(&*panic))),
    }
}

/// Finishes and closes the run of `writer`, also after a write failed, and returns the first error met.
fn close(mut writer: Writer) -> Result<RunClosed, FinishError> {
    let failed = writer.take_failure();
    let lost = writer.lost();
    let closed = writer
        .finish()
        .map_err(FinishError::Finish)
        .and_then(|run| run.close(CloseAs::Closed).map_err(FinishError::Close));
    match failed {
        Some(first) => Err(FinishError::Write { first, lost }),
        None => closed,
    }
}

/// The text of a panic's payload, as `panic!` gives it.
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "a panic without a message".to_owned()
    }
}

/// Guards, and runs of a store ([`StoreRun`](crate::StoreRun)), whose drop met an error, since the process started.
pub fn drop_failures() -> Count<units::Event, u64> {
    Count::new(DROP_FAILURES.load(Ordering::Relaxed))
}

/// Takes the first error the drop of a guard or of a run of a store met, if any not taken yet.
pub fn take_drop_failure() -> Option<FinishError> {
    DROP_FAILURE.lock().unwrap_or_else(PoisonError::into_inner).take()
}
