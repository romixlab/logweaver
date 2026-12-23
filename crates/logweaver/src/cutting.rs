//! The writer's cuts of its project into pieces and its trims of the oldest (CAP-22).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};

use eventfull_store::{PieceListed, ProjectFile, StoreError, WallClock, WallSource};
use exact_units::{Bytes, Count, Seq, units};
use jiff::Timestamp;

use crate::WriteError;
use crate::others::{Other, Removed, others};
/// A piece's number in its project: its place in the chain of pieces.
type PieceSeq = Seq<units::Segment, u64>;

/// The host clock at the start and at the close of the pieces a writer began or closed, by eventfull's piece number.
type Hosts = BTreeMap<u64, (Option<Tick>, Option<Tick>)>;

use crate::files::{Cut, CutRule, Keep, KeepRule, Now, NowSource, Piece, SystemNow, Tick, pieces_to_trim};

/// When the writer cuts its project into a new piece, which of the oldest pieces it trims, and the time it decides by.
///
/// [`Cutting::default`] cuts at the machine's midnight and at 64 MiB, keeps every piece, and reads the system's time.
pub struct Cutting {
    cut: Box<dyn CutRule>,
    keep: Box<dyn KeepRule>,
    /// The time decided by and stamped on the project's entries; `None` for the system's.
    now: Option<Arc<dyn NowSource>>,
    /// The project of a unit being written, whose trims count and remove the unit's other projects too.
    unit: Option<PathBuf>,
    /// Whether to trim once before the first cut.
    trims_first: bool,
}

impl std::fmt::Debug for Cutting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cutting").finish_non_exhaustive()
    }
}

impl Default for Cutting {
    fn default() -> Self {
        Self::new(Cut::default(), Keep::default())
    }
}

impl Cutting {
    /// Cuts as `cut` says and keeps what `keep` keeps, by the system's time.
    pub fn new(cut: impl CutRule + 'static, keep: impl KeepRule + 'static) -> Self {
        Self {
            cut: Box::new(cut),
            keep: Box::new(keep),
            now: None,
            unit: None,
            trims_first: false,
        }
    }

    /// Counts the other projects of the unit that `project` is one of in each trim, a whole one as one piece.
    pub(crate) fn unit(mut self, project: PathBuf) -> Self {
        self.unit = Some(project);
        self
    }

    /// Trims once as the writer begins: for a project just begun, whose first cut may be a day away.
    pub(crate) fn trim_first(mut self) -> Self {
        self.trims_first = true;
        self
    }

    /// Cuts as `cut` says.
    pub fn cut(mut self, cut: impl CutRule + 'static) -> Self {
        self.cut = Box::new(cut);
        self
    }

    /// Keeps what `keep` keeps.
    pub fn keep(mut self, keep: impl KeepRule + 'static) -> Self {
        self.keep = Box::new(keep);
        self
    }

    /// Decides by the time `now` gives, a test's clock; the project's entries take their wall time from it too.
    pub fn now(mut self, now: impl NowSource + 'static) -> Self {
        self.now = Some(Arc::new(now));
        self
    }

    /// The time now, by the source given or the system's.
    pub(crate) fn read_now(&self) -> Now {
        self.now.as_ref().map_or_else(|| SystemNow.now(), |source| source.now())
    }

    /// The label the cut rule gives the period of now: a new project's first piece is named with it.
    pub(crate) fn label_now(&self) -> Option<String> {
        self.cut.label(&self.read_now()).map(|label| label.to_string())
    }

    /// The wall clock of the project's entries: the source given, else `None` for the project's own.
    pub(crate) fn wall_clock(&self) -> Option<WallClock> {
        let source = Arc::clone(self.now.as_ref()?);
        Some(WallClock::Source(Arc::new(WallOf(source))))
    }
}

/// A [`NowSource`] as the wall clock of a project's entries, so a piece's cut is dated by the time it was decided at.
struct WallOf(Arc<dyn NowSource>);

impl std::fmt::Debug for WallOf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WallOf").finish_non_exhaustive()
    }
}

impl WallSource for WallOf {
    fn now(&self) -> Tick {
        let ns = self.0.now().wall.as_nanosecond();
        Tick(i64::try_from(ns).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX }))
    }
}

/// A trim asked for from another thread, and where its answer goes.
type TrimAsked = mpsc::SyncSender<Result<usize, TrimError>>;

/// What the writer's trims met, shared with the handles of the writer ([`Trimmer`]).
#[derive(Debug, Default)]
struct Trims {
    failures: AtomicU64,
    first: Mutex<Option<TrimError>>,
}

impl Trims {
    /// A trim failed: counted, and `error` kept when it is the first kept.
    fn failed(&self, error: Option<TrimError>) {
        self.failures.fetch_add(1, Ordering::Relaxed);
        if let Some(e) = error {
            self.first
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(e);
        }
    }
}

/// A handle to the writer's trims from another thread: a trim on request, and the failures of the trims so far.
#[derive(Clone, Debug)]
pub struct Trimmer {
    asks: mpsc::Sender<TrimAsked>,
    trims: Arc<Trims>,
}

/// Why [`Trimmer::trim`] trimmed nothing.
#[derive(Debug)]
pub enum TrimError {
    /// The writer is not drained any more: it was finished, or its drain thread stopped.
    Stopped,
    /// The store refused the trim or failed in it, and changed nothing. It is counted in [`Trimmer::failures`] too.
    Store(StoreError),
    /// The trim took `removed` pieces off the project, but some of their files could not be deleted. It is counted in
    /// [`Trimmer::failures`] too; the project writes on, and the next trim deletes the files left first.
    Left {
        /// The pieces taken off the project.
        removed: usize,
        /// Why the first file left was not deleted.
        error: StoreError,
    },
    /// The trim let go projects of the unit that this build cannot read, and left them as they are: a newer build may
    /// read them. It is counted in [`Trimmer::failures`] too.
    Unread {
        /// The pieces that went, of the other projects.
        removed: usize,
        /// How many projects it left.
        left: usize,
        /// The first of them.
        path: PathBuf,
        /// Why that one does not read.
        error: Box<StoreError>,
    },
}

impl std::fmt::Display for TrimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => f.write_str("the writer is not drained any more"),
            Self::Store(_) => f.write_str("the trim of the project's oldest pieces failed"),
            Self::Left { removed, .. } => {
                write!(
                    f,
                    "the trim took {removed} pieces off the project but left files it could not delete"
                )
            }
            Self::Unread { left, path, .. } => write!(
                f,
                "the trim left {left} old log projects that this build cannot read, the first {}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for TrimError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Stopped => None,
            Self::Store(e) | Self::Left { error: e, .. } => Some(e),
            Self::Unread { error, .. } => Some(&**error),
        }
    }
}

impl Trimmer {
    /// Trims now, at the writer's next drain, and waits for it: how many pieces went.
    ///
    /// Blocks until the writer's next drain; call it from a thread other than the one that drains the writer.
    ///
    /// # Errors
    ///
    /// When the writer is not drained any more, the store failed in the trim, or files of the pieces it took off
    /// were left ([`TrimError::Left`]).
    pub fn trim(&self) -> Result<usize, TrimError> {
        let (answer, answered) = mpsc::sync_channel(1);
        self.asks.send(answer).map_err(|_gone| TrimError::Stopped)?;
        answered.recv().map_err(|_gone| TrimError::Stopped)?
    }

    /// Trims that failed since the writer began, its own and those asked for; the pieces each left are tried again
    /// at the next trim.
    pub fn failures(&self) -> Count<units::Event, u64> {
        Count::new(self.trims.failures.load(Ordering::Relaxed))
    }

    /// Takes the first error of the writer's own trims, after its cuts and as it begins a project, if any not taken yet. A trim
    /// asked for ([`Self::trim`]) returns its error instead.
    pub fn take_failure(&self) -> Option<TrimError> {
        self.trims.first.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The piece being written, as the cut rule sees it.
#[derive(Debug)]
struct Current {
    seq: PieceSeq,
    path: PathBuf,
    piece: Piece,
}

/// The writer's state of its cuts: the rules, the piece being written, the host clock at the cuts it made.
pub(crate) struct Cuts {
    rules: Cutting,
    current: Current,
    /// The host clock at the start and at the close of each piece this writer began or closed, by seq.
    hosts: Hosts,
    trims: Arc<Trims>,
    asks: mpsc::Receiver<TrimAsked>,
    asked: mpsc::Sender<TrimAsked>,
    /// The seq just past the piece files the last trim took off the project but left in its folder: the next trim
    /// deletes them, even when the keep rule takes no piece.
    left_past: Option<u64>,
}

impl Cuts {
    /// The cuts of `project` by `rules`, the piece being written read, none before it.
    pub(crate) fn new(rules: Cutting, project: &ProjectFile) -> Result<Self, WriteError> {
        let now = rules.read_now();
        let current = current(project, &now)?;
        let trims_first = rules.trims_first;
        let (asked, asks) = mpsc::channel();
        let mut cuts = Self {
            rules,
            current,
            hosts: BTreeMap::new(),
            left_past: None,
            trims: Arc::default(),
            asks,
            asked,
        };
        if trims_first {
            cuts.trim(project, &now);
        }
        Ok(cuts)
    }

    /// A handle to the trims from another thread.
    pub(crate) fn trimmer(&self) -> Trimmer {
        Trimmer {
            asks: self.asked.clone(),
            trims: Arc::clone(&self.trims),
        }
    }

    /// The time now, by the rules' source.
    pub(crate) fn now(&self) -> Now {
        self.rules.read_now()
    }

    /// Whether the piece being written is cut at `now`.
    pub(crate) fn due(&self, now: &Now) -> bool {
        self.rules.cut.due(&self.current.piece, now)
    }

    /// Reads the size of the piece being written from its file.
    pub(crate) fn measure(&mut self) -> Result<(), WriteError> {
        let metadata = std::fs::metadata(&self.current.path).map_err(WriteError::PieceSize)?;
        self.current.piece.bytes = Bytes::new(metadata.len());
        Ok(())
    }

    /// Cuts `project` at `now`: the piece begun is named by the rule's label, or by the label in force.
    pub(crate) fn cut(&mut self, project: &ProjectFile, now: &Now) -> Result<(), WriteError> {
        match self.rules.cut.label(now) {
            Some(label) => project.cut_labelled(Some(&label.to_string()))?,
            None => project.cut()?,
        }
        let closed = self.hosts.entry(self.current.seq.get()).or_default();
        closed.1 = Some(now.host);
        let mut current = current(project, now)?;
        current.piece.wall_first = now.wall;
        current.piece.host_began = Some(now.host);
        self.hosts.entry(current.seq.get()).or_default().0 = Some(now.host);
        self.current = current;
        Ok(())
    }

    /// Trims the oldest pieces of `project` that the keep rule lets go at `now`: how many went. A failure never
    /// fails the writer: it is counted and kept, and the pieces it left are tried again at the next trim.
    pub(crate) fn trim(&mut self, project: &ProjectFile, now: &Now) -> usize {
        let trimmed = self.trim_once(project, now);
        self.note(trimmed)
    }

    /// How many pieces a trim removed, its failure kept for [`Trimmer::failures`].
    fn note(&self, trimmed: Result<usize, TrimError>) -> usize {
        match trimmed {
            Ok(removed) => removed,
            Err(TrimError::Stopped) => 0,
            Err(error) => {
                let removed = match &error {
                    TrimError::Left { removed, .. } | TrimError::Unread { removed, .. } => *removed,
                    TrimError::Store(_) | TrimError::Stopped => 0,
                };
                self.trims.failed(Some(error));
                removed
            }
        }
    }

    /// Answers the trims asked for since the last drain, each with its own result; a failure is counted.
    pub(crate) fn answer_asks(&mut self, project: &ProjectFile) {
        // Taken before the first answer: an asker that asks again at once waits for the next drain, after this one's cut
        let waiting: Vec<TrimAsked> = self.asks.try_iter().collect();
        for answer in waiting {
            let now = self.now();
            let trimmed = self.trim_once(project, &now);
            if trimmed.is_err() {
                self.trims.failed(None);
            }
            // the asker may have gone: its answer is then let go
            let _sent = answer.send(trimmed);
        }
    }

    /// Trims the pieces the keep rule takes, and the files an earlier trim left: how many pieces went off the project.
    fn trim_once(&mut self, project: &ProjectFile, now: &Now) -> Result<usize, TrimError> {
        let listed = project.pieces().map_err(TrimError::Store)?;
        let pieces = facts(&listed, &self.hosts, now);
        let beside = self.rules.unit.as_deref().map_or(Ok(Vec::new()), others);
        let beside = beside.map_err(TrimError::Store)?;
        let (all, own) = merged(&pieces, &beside);
        let all_gone = pieces_to_trim(&*self.rules.keep, &all, now);
        let gone = own.iter().take(all_gone).filter(|own| **own).count();
        let mut removed = 0_usize;
        let mut unread = 0_usize;
        let mut first = None;
        for other in beside.iter().take(all_gone.saturating_sub(gone)) {
            match other.remove().map_err(TrimError::Store)? {
                Removed::Files(files) => removed = removed.saturating_add(files),
                Removed::Unread(error) => {
                    unread = unread.saturating_add(1);
                    first.get_or_insert_with(|| (other.path().to_owned(), error));
                }
            }
        }
        removed = removed.saturating_add(self.trim_own(project, &listed, gone)?);
        match first {
            None => Ok(removed),
            Some((path, error)) => Err(TrimError::Unread {
                removed,
                left: unread,
                path,
                error: Box::new(error),
            }),
        }
    }

    /// Takes the `gone` oldest of the pieces `listed` off `project`, and deletes the files an earlier trim left.
    fn trim_own(&mut self, project: &ProjectFile, listed: &[PieceListed], gone: usize) -> Result<usize, TrimError> {
        let kept = listed.get(gone).filter(|_| gone > 0).map(|p| p.seq);
        let past = match (kept, self.left_past) {
            (Some(kept), Some(left)) => kept.max(left),
            (kept, left) => match kept.or(left) {
                Some(past) => past,
                None => return Ok(0),
            },
        };
        let trimmed = project.trim(past).map_err(TrimError::Store)?;
        self.hosts.retain(|seq, _| *seq >= past);
        self.left_past = trimmed.left.as_ref().map(|_| past);
        match trimmed.left {
            None => Ok(trimmed.removed),
            Some(left) => Err(TrimError::Left {
                removed: trimmed.removed,
                error: left.error,
            }),
        }
    }
}

/// The piece of `project` being written; those before it are not read.
fn current(project: &ProjectFile, now: &Now) -> Result<Current, WriteError> {
    let written = project.piece_written()?.ok_or(WriteError::NoPiece)?;
    Ok(Current {
        seq: PieceSeq::new(written.seq),
        path: written.path,
        piece: Piece {
            bytes: Bytes::new(written.bytes),
            wall_first: written.first_wall.map_or(now.wall, timestamp),
            wall_last: now.wall,
            host_began: None,
            host_closed: None,
        },
    })
}

/// The project's own `pieces` and the projects `beside` it as one list, the longest unwritten first, and whether each is
/// an own piece. The own ones keep their order, and the last of them, the one being written, stays last.
fn merged(pieces: &[Piece], beside: &[Other]) -> (Vec<Piece>, Vec<bool>) {
    let (written, closed) = pieces
        .split_last()
        .map_or((None, pieces), |(last, before)| (Some(last), before));
    let mut beside = beside.iter().map(|o| o.piece).peekable();
    let mut all = Vec::new();
    for piece in closed {
        while let Some(other) = beside.next_if(|o| o.wall_last < piece.wall_last) {
            all.push((other, false));
        }
        all.push((*piece, true));
    }
    all.extend(beside.map(|other| (other, false)));
    all.extend(written.map(|piece| (*piece, true)));
    all.into_iter().unzip()
}

/// What the cut and keep rules know of `listed`, oldest first: a piece's last wall time is the next one's first, the
/// last piece's is `now`.
fn facts(listed: &[PieceListed], hosts: &Hosts, now: &Now) -> Vec<Piece> {
    let mut out = Vec::with_capacity(listed.len());
    for (k, p) in listed.iter().enumerate() {
        let next_first = listed.get(k.saturating_add(1)).and_then(|n| n.first_wall);
        let first = p.first_wall.map_or(now.wall, timestamp);
        let last = match next_first {
            Some(next) => timestamp(next),
            None if k.saturating_add(1) == listed.len() => now.wall,
            None => p.last_wall.map_or(first, timestamp),
        };
        let (host_began, host_closed) = hosts.get(&p.seq).copied().unwrap_or_default();
        out.push(Piece {
            bytes: Bytes::new(p.bytes),
            wall_first: first,
            wall_last: last,
            host_began,
            host_closed,
        });
    }
    out
}

/// `wall`, ns since the Unix epoch, as a timestamp: clamped to the calendar's range.
fn timestamp(wall: Tick) -> Timestamp {
    Timestamp::from_nanosecond(i128::from(wall.0)).unwrap_or(if wall.0 < 0 { Timestamp::MIN } else { Timestamp::MAX })
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use eventfull_core::{Actor, ActorId};
    use eventfull_store::{ProjectLayout, ProjectOptions};

    use super::*;

    /// Asks for another trim each time it is asked what goes, as a caller does that asks again once it is answered.
    struct AsksAgain {
        asks: Arc<OnceLock<mpsc::Sender<TrimAsked>>>,
        asked: Arc<AtomicU64>,
    }

    impl KeepRule for AsksAgain {
        fn expired(&self, _pieces: &[Piece], _now: &Now) -> usize {
            // Before there is a writer to ask
            let Some(asks) = self.asks.get() else {
                return 0;
            };
            let before = self.asked.fetch_add(1, Ordering::Relaxed);
            assert!(before < 10, "one drain answers asks without an end");
            let (answer, _answered) = mpsc::sync_channel(1);
            asks.send(answer).unwrap();
            0
        }
    }

    #[test]
    fn a_drain_answers_only_the_trims_asked_for_before_it() {
        let root = tempfile::tempdir().unwrap();
        let actor = Actor {
            id: ActorId(1),
            session: 0,
        };
        let mut options = ProjectOptions::new(actor, "asks-again");
        options.layout = ProjectLayout::Pieces;
        let project = ProjectFile::create(&root.path().join("app"), options).unwrap();
        let (asks, asked) = (Arc::new(OnceLock::new()), Arc::new(AtomicU64::new(0)));
        let rule = AsksAgain {
            asks: Arc::clone(&asks),
            asked: Arc::clone(&asked),
        };
        let mut cuts = Cuts::new(Cutting::default().keep(rule), &project).unwrap();
        asks.set(cuts.trimmer().asks).unwrap();

        let (answer, answered) = mpsc::sync_channel(1);
        cuts.trimmer().asks.send(answer).unwrap();
        for drain in 1..=2 {
            cuts.answer_asks(&project);
            assert_eq!(
                asked.load(Ordering::Relaxed),
                drain,
                "one ask was waiting at drain {drain}"
            );
        }
        assert_eq!(answered.recv().unwrap().unwrap(), 0, "the first asker is answered");
    }
}
