//! The projects a start leaves as they are: what they hold cannot be read, or a build with another file format began
//! them (CAP-37).
//!
//! A run never goes without a log because of what an earlier build left: the start takes the next project, and
//! [`Logging::passed_over`](crate::Logging::passed_over) and the log's first records say why.

use std::error::Error;
use std::fmt;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use eventfull_core::WireVersion;
use eventfull_store::{Described, Refused, StoreError};
use logweaver_marks::{info, warn};
use shrink_wrap::prelude::*;
use ww_tape::{Block, DescribeOwned, block_len};
use ww_tape_fs::chain::piece_files;

/// The projects a start passes over at most for what they hold; those other processes hold are not counted.
pub(super) const PASSED_MAX: u16 = 64;

/// Bytes of a project's first piece its format is read from, after the piece's head where that is longer: the
/// definitions lie before the first record. A head has a row of 96 bytes for each track of the pieces before it, so the
/// oldest piece a trim leaves can begin with hundreds of KiB of them.
const HEAD_BYTES_MAX: u64 = 64 << 10;

/// A project a start left as it is, and why: the run is in a later one.
#[derive(Debug)]
pub struct PassedOver {
    /// The project's folder.
    pub path: PathBuf,
    /// Why the run is not in it.
    pub why: PassedWhy,
}

/// Why a start passed over a project.
#[derive(Debug)]
pub enum PassedWhy {
    /// It cannot be opened for what it holds: damage, or a format only a newer build reads.
    Unreadable(StoreError),
    /// A build with another file format began it. This build reads it; that build could not read what this one adds.
    OtherFormat {
        /// The crate whose saved types differ.
        krate: &'static str,
        /// The version of them the project was begun with.
        project: WireVersion,
        /// The version this build states in a project it begins.
        writes: WireVersion,
    },
}

impl fmt::Display for PassedOver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = self.path.display();
        match &self.why {
            PassedWhy::Unreadable(e) => write!(f, "the log project {path} could not be opened: {e}"),
            PassedWhy::OtherFormat { krate, project, writes } => write!(
                f,
                "the log project {path} is left to the build that began it: it is of {krate} {project}, this build writes {writes}"
            ),
        }
    }
}

impl Error for PassedOver {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.why {
            PassedWhy::Unreadable(e) => Some(e),
            PassedWhy::OtherFormat { .. } => None,
        }
    }
}

impl PassedOver {
    /// The project at `path`, which `error` refused.
    pub(super) fn unreadable(path: &Path, error: StoreError) -> Self {
        Self {
            path: path.to_owned(),
            why: PassedWhy::Unreadable(error),
        }
    }

    /// Whether its format is the reason, not damage.
    pub(super) fn is_of_format(&self) -> bool {
        matches!(
            self.why,
            PassedWhy::OtherFormat { .. }
                | PassedWhy::Unreadable(StoreError::Refused(
                    Refused::WireLine { .. } | Refused::OtherFormat { .. } | Refused::OtherLayout { .. }
                ))
        )
    }

    /// Writes it into the log now begun: a warning when the project cannot be opened.
    pub(super) fn log(&self) {
        let project = self.path.display().to_string();
        let why = self.to_string();
        match self.why {
            PassedWhy::Unreadable(_) => warn!("log.passed_over", project: str = &project, why: str = &why),
            PassedWhy::OtherFormat { .. } => info!("log.passed_over", project: str = &project, why: str = &why),
        }
    }
}

/// The project at `path` as passed over when a build with another file format began it and this one could go on in it.
///
/// `None` for one of this build's format, and for one whose start says nothing: its open says what it is.
pub(super) fn other_format(path: &Path) -> Option<PassedOver> {
    let stated = Stated::read(path)?;
    let tape = ww_tape::WIRE;
    // What this build states in a project it begins: older than its own version while the project holds no blobs
    let ours = eventfull_core::type_ref("").wire.unwrap_or(eventfull_core::VERSION);
    let differs = |krate, project, writes| PassedOver {
        path: path.to_owned(),
        why: PassedWhy::OtherFormat { krate, project, writes },
    };
    // The open refuses what this build does not read, and says it better
    if !eventfull_core::reads_wire(eventfull_core::VERSION, Some(stated.contract)) || stated.tape.line.0 > tape.line.0 {
        None
    } else if stated.contract != ours {
        Some(differs("eventfull_core", stated.contract, ours))
    } else {
        (stated.tape != tape).then(|| differs("ww_tape", stated.tape, tape))
    }
}

/// The versions of the saved types a project was begun with, as the start of its first piece states them.
struct Stated {
    contract: WireVersion,
    tape: WireVersion,
}

impl Stated {
    /// Read from the project at `path`; `None` when its start does not state both.
    fn read(path: &Path) -> Option<Self> {
        let first = piece_files(path).ok()?.into_iter().next()?.path;
        let mut bytes = Vec::new();
        let mut file = std::fs::File::open(first).ok()?;
        (&mut file).take(HEAD_BYTES_MAX).read_to_end(&mut bytes).ok()?;
        // at most `ww_tape::MAX_BLOCK_LEN`: a longer one is no block
        let head = u64::try_from(block_len(&bytes).ok()?).ok()?;
        if head >= HEAD_BYTES_MAX {
            file.take(head).read_to_end(&mut bytes).ok()?;
        }
        Self::of(&bytes)
    }

    /// What the definitions in `bytes`, a piece's start, state before its first record.
    fn of(bytes: &[u8]) -> Option<Self> {
        let mut described = Described::default();
        let mut tape = None;
        let mut rest = bytes;
        let mut decoded = Vec::new();
        // the first block is the piece's head; one not whole ends the walk
        while let Some((block, after)) = block_len(rest).ok().and_then(|len| rest.split_at_checked(len)) {
            rest = after;
            let block = Block::read(block).ok()?;
            if !block.body_known() {
                continue;
            }
            for record in block.decode(&mut decoded).ok()?.records() {
                let record = record.ok()?;
                if !record.track.is_definitions() {
                    rest = &[];
                    break;
                }
                if let Ok(DescribeOwned::Producer(producer)) = DescribeOwned::from_ww_bytes_owned(record.item) {
                    tape = producer.wire;
                }
                described.take(record.item).ok()?;
            }
        }
        // the open refuses a version this build does not read before it is taken here
        Some(Self {
            contract: described.wire()?,
            tape: tape?,
        })
    }
}

/// Whether `error`, met in a project that is there, lies in what the project holds, so the next one can be written: a
/// power failure took a page of it, it has no piece, or a newer program wrote it. An error of the system itself, such
/// as a missing right or a full disk, would meet the next project too.
pub(super) fn lies_in_the_project(error: &StoreError) -> bool {
    !caused(error, |e| {
        e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::UnexpectedEof))
    })
}

/// Whether `is` holds for `error` or one of its causes.
pub(super) fn caused(error: &StoreError, is: impl Fn(&(dyn Error + 'static)) -> bool) -> bool {
    let mut next: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(cause) = next {
        if is(cause) {
            return true;
        }
        next = cause.source();
    }
    false
}
