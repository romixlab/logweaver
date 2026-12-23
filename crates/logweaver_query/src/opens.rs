//! What a source has opened of a PC's logs, kept so that the next question does not open it again.
//!
//! Most of the time a question takes goes into opening piece files, and one question reads a run several times: to
//! find it, for its lines, for its losses, for its end. So each piece's project entries and each run's opened chain
//! are kept in an [`Opens`], the least recently used let go. Nothing else in this crate opens a run by its files.
//!
//! What is kept is told by the files it was read from: the path, size and time of each ([`PieceFile`]), as its folder
//! was listed before the read. A piece still written has another size at the next listing, so it is read again.
//!
//! The lock is held to look up and to put, never while a file is read. Two threads that want one run at the same
//! moment may both open it, and the later one is kept.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::iter;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use eventfull_core::{CallOwned, EntryOwned, RunId, RunState};
use eventfull_store::{
    ChainReader, Damage, OpenFiles, PieceFiles, PieceSources, ProjectFile, ProjectPieces, ReadMode, StoreError,
    TrackOwner,
};
use eventfull_time::{At, Tick};
use exact_units::Bytes;
use logweaver::{UTC_CLOCK, tracks};
use logweaver_answer::{Gap, Utc};
use shrink_wrap::prelude::*;
use ww_tape::reader::ByteSource;

use crate::align::Clocks;
use crate::join::{JoinError, Run, Runs};
use crate::scan::thread_name;
use crate::sites::Sites;

/// Pieces whose entries are kept at most.
pub(crate) const ENTRIES_MAX: usize = 16_384;

/// Projects whose runs' states are kept at most.
const STATES_MAX: usize = 1_024;

/// Runs kept open at most.
const RUNS_OPEN_MAX: usize = 512;

/// Sets of open files.
const FILE_SETS: usize = 16;

/// Files a set keeps open at most: 256 in all, a quarter of what systems let a process open.
const SET_FILES_MAX: NonZeroUsize = NonZeroUsize::new(16).expect("16 is not 0");

/// Threads that read files at once at most, also on a PC with more cores.
const READERS_MAX: usize = 16;

/// Hex digits of a git commit a version is given with.
const COMMIT_DIGITS: usize = 12;

type Chain = ChainReader<ProjectPieces>;

/// A piece file as it was when its folder was listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PieceFile {
    pub(crate) path: PathBuf,
    pub(crate) size: Bytes<u64>,
    /// When it was last written, as its file system says; `None` when it does not.
    pub(crate) written: Option<Utc>,
}

/// The files opened so far and what was read of them.
pub(crate) struct Opens {
    /// The files open now, in sets with a limit each. A set has one lock, taken at every read, so threads that read
    /// other runs work on other sets.
    files: [Arc<OpenFiles>; FILE_SETS],
    kept: Mutex<Kept>,
}

struct Kept {
    /// By the piece's path.
    entries: Recent<PathBuf, (PieceFile, Arc<Entries>)>,
    /// By the project's path.
    states: Recent<PathBuf, (Vec<PieceFile>, Arc<States>)>,
    /// By the run and its first piece's path.
    runs: Recent<(RunId, PathBuf), Arc<OpenRun>>,
}

/// The runs of a project as its entries say.
pub(crate) type States = BTreeMap<RunId, RunState>;

impl Default for Opens {
    fn default() -> Self {
        Self {
            files: std::array::from_fn(|_| OpenFiles::new(SET_FILES_MAX)),
            kept: Mutex::new(Kept {
                entries: Recent::new(ENTRIES_MAX),
                states: Recent::new(STATES_MAX),
                runs: Recent::new(RUNS_OPEN_MAX),
            }),
        }
    }
}

impl fmt::Debug for Opens {
    /// How much is kept: what the runs hold may be private.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (pieces, runs) = {
            let kept = self.kept();
            (kept.entries.held.len(), kept.runs.held.len())
        };
        f.debug_struct("Opens")
            .field("pieces", &pieces)
            .field("runs", &runs)
            .finish_non_exhaustive()
    }
}

impl Opens {
    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The set that files read for `of` are opened in.
    fn files_of(&self, of: &impl Hash) -> &Arc<OpenFiles> {
        let mut hasher = DefaultHasher::new();
        of.hash(&mut hasher);
        let [first, ..] = &self.files;
        let at = usize::try_from(hasher.finish()).unwrap_or(0).checked_rem(FILE_SETS);
        at.and_then(|at| self.files.get(at)).unwrap_or(first)
    }

    /// The project entries of `piece`. One removed since it was listed has none, and that is no gap.
    pub(crate) fn entries(&self, piece: &PieceFile) -> Arc<Entries> {
        let held = self.kept().entries.get(&piece.path);
        if let Some((_, entries)) = held.filter(|(of, _)| of == piece) {
            return entries;
        }
        match read_entries(self.files_of(&piece.path), piece) {
            Ok(entries) => {
                let entries = Arc::new(entries);
                let kept = (piece.clone(), Arc::clone(&entries));
                self.kept().entries.put(piece.path.clone(), kept);
                entries
            }
            // Not kept: the next question tries again
            Err(OpenError::Gone) => Arc::default(),
            Err(e) => Arc::new(Entries {
                gaps: vec![unread(&piece.path, &e)],
                ..Entries::default()
            }),
        }
    }

    /// The runs of the project at `path`, whose files are `pieces`; those whose bytes were removed are left out.
    pub(crate) fn states(&self, path: &Path, pieces: &[PieceFile]) -> Result<Arc<States>, StoreError> {
        let held = self.kept().states.get(path);
        if let Some((_, states)) = held.filter(|(of, _)| of == pieces) {
            return Ok(states);
        }
        let runs = ProjectFile::read_state(path)?.runs;
        let states: Arc<States> = Arc::new(runs.into_iter().filter(|(_, run)| !run.removed).collect());
        let kept = (pieces.to_vec(), Arc::clone(&states));
        self.kept().states.put(path.to_owned(), kept);
        Ok(states)
    }

    /// Run `id`, whose records lie in `pieces`. Those removed since they were listed are left out
    /// ([`OpenRun::pieces`]).
    pub(crate) fn run(&self, id: RunId, pieces: &[PieceFile]) -> Result<Arc<OpenRun>, OpenError> {
        let first = pieces.first().ok_or(OpenError::Gone)?;
        let held = self.kept().runs.get(&(id, first.path.clone()));
        if let Some(run) = held.filter(|run| run.pieces == pieces) {
            return Ok(run);
        }
        let run = Arc::new(OpenRun::read(self.files_of(&id), id, pieces)?);
        if let Some(first) = run.pieces.first() {
            let key = (id, first.path.clone());
            self.kept().runs.put(key, Arc::clone(&run));
        }
        Ok(run)
    }
}

/// Values by key, at most a number of them: the least recently used is let go.
struct Recent<K, V> {
    max: usize,
    /// The number of the last use.
    turn: u64,
    held: BTreeMap<K, (u64, V)>,
    by_turn: BTreeMap<u64, K>,
}

impl<K: Ord + Clone, V: Clone> Recent<K, V> {
    const fn new(max: usize) -> Self {
        Self {
            max,
            turn: 0,
            held: BTreeMap::new(),
            by_turn: BTreeMap::new(),
        }
    }

    fn get<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: std::borrow::Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let (turn, value) = self.held.get_mut(key)?;
        let key = self.by_turn.remove(turn)?;
        self.turn = self.turn.saturating_add(1);
        *turn = self.turn;
        self.by_turn.insert(self.turn, key);
        Some(value.clone())
    }

    fn put(&mut self, key: K, value: V) {
        self.turn = self.turn.saturating_add(1);
        if let Some((before, _)) = self.held.insert(key.clone(), (self.turn, value)) {
            self.by_turn.remove(&before);
        }
        self.by_turn.insert(self.turn, key);
        while self.held.len() > self.max {
            let Some((_, oldest)) = self.by_turn.pop_first() else {
                break;
            };
            self.held.remove(&oldest);
        }
    }
}

/// Why nothing of a run or a piece could be opened.
#[derive(Debug)]
pub(crate) enum OpenError {
    /// None of its files is there any more: they were trimmed since they were listed.
    Gone,
    /// The store refused its files.
    Store(Box<StoreError>),
    /// Its lanes could not be told.
    Join(Box<JoinError>),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone => f.write_str("its files are gone"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Join(e) => write!(f, "{e}"),
        }
    }
}

impl Error for OpenError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Gone => None,
            Self::Store(e) => Some(&**e),
            Self::Join(e) => Some(&**e),
        }
    }
}

impl From<StoreError> for OpenError {
    fn from(e: StoreError) -> Self {
        Self::Store(Box::new(e))
    }
}

impl From<JoinError> for OpenError {
    fn from(e: JoinError) -> Self {
        Self::Join(Box::new(e))
    }
}

/// `error` and its causes in one line, a cause the text before already names left out.
pub(crate) fn causes(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        let cause_text = cause.to_string();
        if !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        next = cause.source();
    }
    text
}

/// Whether the system gave `kind` as the reason of `error`.
fn is_caused_by(error: &(dyn Error + 'static), kind: io::ErrorKind) -> bool {
    let mut next = Some(error);
    while let Some(error) = next {
        if error
            .downcast_ref::<io::Error>()
            .is_some_and(|error| error.kind() == kind)
        {
            return true;
        }
        next = error.source();
    }
    false
}

/// The gap of `what`, which `error` kept from being read: a missing right when the system refused the access.
pub(crate) fn unread(what: &Path, error: &(dyn Error + 'static)) -> Gap {
    let what = what.display().to_string();
    if is_caused_by(error, io::ErrorKind::PermissionDenied) {
        Gap::NoRight {
            what,
            right: "read access".to_owned(),
        }
    } else {
        Gap::Unreadable {
            what,
            why: causes(error),
        }
    }
}

/// The tracks of an owner in piece files.
struct Opened {
    chain: Chain,
    /// The files it was opened from.
    pieces: Vec<PieceFile>,
    /// What of them does not read.
    gaps: Vec<Gap>,
}

/// Opens the tracks of `owner` in `pieces`, without those that are gone.
fn open(files: &Arc<OpenFiles>, pieces: &[PieceFile], owner: TrackOwner) -> Result<Opened, OpenError> {
    let mut pieces = pieces.to_vec();
    while !pieces.is_empty() {
        let paths = pieces.iter().map(|piece| piece.path.clone()).collect();
        let sources = ProjectPieces::File(PieceFiles::new(paths, Arc::clone(files)));
        let chain = ChainReader::open_as(sources, ReadMode::Prefix, owner)?;
        let is_gone = |error: &StoreError| is_caused_by(error, io::ErrorKind::NotFound);
        let unread = chain.unread().iter();
        let gone: BTreeSet<usize> = unread.filter(|(_, e)| is_gone(e)).map(|(at, _)| *at).collect();
        if gone.is_empty() {
            let gaps = lacks(&chain, &pieces);
            return Ok(Opened { chain, pieces, gaps });
        }
        let left = pieces.into_iter().enumerate().filter(|(at, _)| !gone.contains(at));
        pieces = left.map(|(_, piece)| piece).collect();
    }
    Err(OpenError::Gone)
}

/// The gaps of what of `pieces` does not read, by the `chain` of them.
fn lacks(chain: &Chain, pieces: &[PieceFile]) -> Vec<Gap> {
    let mut gaps = Vec::new();
    for (source, error) in chain.unread() {
        gaps.extend(pieces.get(*source).map(|piece| unread(&piece.path, error)));
    }
    for Damage {
        source, offset, len, ..
    } in chain.damage()
    {
        gaps.extend(pieces.get(source).map(|piece| Gap::Unreadable {
            what: piece.path.display().to_string(),
            why: format!("{len} bytes at offset {offset} do not read"),
        }));
    }
    gaps
}

/// The project entries of one piece.
#[derive(Debug, Default)]
pub(crate) struct Entries {
    /// When the piece starts: the time of its cut, else of its earliest entry.
    pub(crate) first: Option<Utc>,
    pub(crate) began: Vec<(RunId, Utc)>,
    pub(crate) closed: Vec<(RunId, Utc)>,
    /// The bytes at its end that do not read: a loss, unless a process is writing them.
    pub(crate) torn: Option<Gap>,
    /// What else of it does not read.
    pub(crate) gaps: Vec<Gap>,
}

fn read_entries(files: &Arc<OpenFiles>, piece: &PieceFile) -> Result<Entries, OpenError> {
    let Opened { chain, gaps, .. } = open(files, std::slice::from_ref(piece), TrackOwner::Entries)?;
    let mut numbers = chain.entry_order().to_vec();
    numbers.sort_unstable();
    numbers.dedup();
    let mut found = Entries {
        torn: torn_end(&piece.path, &chain),
        gaps,
        ..Entries::default()
    };
    let mut cut = None;
    for (_, bytes) in numbers.iter().flat_map(|number| chain.records(*number)) {
        let entry = match EntryOwned::from_ww_bytes_owned(bytes) {
            Ok(entry) => entry,
            Err(e) => {
                found.gaps.push(Gap::Unreadable {
                    what: piece.path.display().to_string(),
                    why: format!("an entry of the project does not decode: {e:?}"),
                });
                continue;
            }
        };
        let wall = Utc(entry.wall.0);
        found.first = Some(found.first.map_or(wall, |first| first.min(wall)));
        match entry.call {
            CallOwned::PieceCut(_) => cut = Some(wall),
            CallOwned::Began(tracks) => found.began.push((tracks.run, wall)),
            CallOwned::Closed(closed) => found.closed.push((closed.run, wall)),
            _ => {}
        }
    }
    found.first = cut.or(found.first);
    Ok(found)
}

/// The gap of the bytes at the end of the piece file at `path` that do not read, by the `chain` of it alone.
fn torn_end(path: &Path, chain: &Chain) -> Option<Gap> {
    if !chain.unread().is_empty() {
        // The file did not open, which its own gap says
        return None;
    }
    match torn_bytes(chain) {
        Ok(torn) if torn == Bytes::new(0) => None,
        Ok(torn) => Some(Gap::Unreadable {
            what: path.display().to_string(),
            why: format!("{} bytes at its end do not read", torn.get()),
        }),
        Err(e) => Some(unread(path, &*e)),
    }
}

/// How many bytes at the end of the one file of `chain` do not read: all of them when no piece begins there.
fn torn_bytes(chain: &Chain) -> Result<Bytes<u64>, Box<dyn Error>> {
    let size = chain.sources().open(chain.sources().first())?.size()?;
    let numbers = chain.pieces().first()..chain.pieces().end();
    let last = numbers
        .filter_map(|at| chain.piece_info(at))
        .max_by_key(|piece| piece.start);
    let reads_to = last.map_or(0, |piece| piece.cut.unwrap_or(size));
    Ok(Bytes::new(size.saturating_sub(reads_to)))
}

/// A run opened over its pieces, and what is read once at its opening.
pub(crate) struct OpenRun {
    /// The files it was opened from.
    pub(crate) pieces: Vec<PieceFile>,
    pub(crate) run: Arc<Run<ProjectPieces>>,
    /// The name of each lane's thread.
    pub(crate) names: Arc<[String]>,
    pub(crate) sites: Arc<Sites>,
    /// From the clocks of its lanes and of its losses to UTC.
    pub(crate) clocks: Arc<Clocks>,
    /// Why its callsites or clocks do not read; those are empty then, and no line of it can be given.
    pub(crate) unfit: Option<String>,
    /// The version of the program that wrote it, with its git commit where known.
    pub(crate) version: String,
    /// The time of its newest record.
    pub(crate) last: Option<Utc>,
    /// What of its files does not read.
    pub(crate) gaps: Vec<Gap>,
}

impl OpenRun {
    fn read(files: &Arc<OpenFiles>, id: RunId, pieces: &[PieceFile]) -> Result<Self, OpenError> {
        let Opened { chain, pieces, gaps } = open(files, pieces, TrackOwner::Of(id.to_tape()))?;
        let version = version_of(&chain);
        let mut unfit = None;
        let sites = Sites::read(&chain).unwrap_or_else(|e| {
            unfit = Some(causes(&e));
            Sites::default()
        });
        let run = Runs::new([chain])?.runs.pop().ok_or(OpenError::Gone)?;
        let clocks = clocks_of(&run).unwrap_or_else(|e| {
            unfit = Some(causes(&e));
            Clocks::new(Vec::new(), [], UTC_CLOCK)
        });
        let mut opened = Self {
            pieces,
            names: run.lanes.iter().map(|lane| thread_name(&run, lane)).collect(),
            run: Arc::new(run),
            sites: Arc::new(sites),
            clocks: Arc::new(clocks),
            unfit,
            version,
            last: None,
            gaps,
        };
        let newest = opened.newest_end();
        let unread_of = |why: &(dyn Error + 'static)| opened.pieces.last().map(|piece| unread(&piece.path, why));
        let unknown = match (&opened.unfit, &newest) {
            (Some(why), _) => unread_of(&io::Error::other(why.clone())),
            (None, Err(e)) => unread_of(e),
            (None, Ok(_)) => None,
        };
        opened.last = newest.ok().flatten();
        opened.gaps.extend(unknown);
        Ok(opened)
    }

    /// The end of the newest record that a map puts on UTC.
    fn newest_end(&self) -> Result<Option<Utc>, StoreError> {
        let mut last = None;
        for lane in &self.run.lanes {
            let Some(end) = self.run.chain.event_reads(lane.track)?.latest_end() else {
                continue;
            };
            let at = self.clocks.align(At::new(lane.clock, Tick(end))).ok();
            last = last.max(at.map(|mapped| Utc(mapped.at.tick.0)));
        }
        Ok(last)
    }
}

/// The maps to UTC from the clocks of the lanes of `run` and of its losses.
fn clocks_of(run: &Run<ProjectPieces>) -> Result<Clocks, crate::align::AlignError> {
    let described = run.chain.described();
    let losses = described.tracks.values().find(|def| def.label == tracks::LOSSES);
    let of_losses = losses.and_then(|def| described.clocks.get(&def.clock.get()));
    let mut clocks: Vec<_> = run.lanes.iter().map(|lane| lane.clock).collect();
    clocks.extend(of_losses.map(|clock| clock.key()));
    clocks.dedup();
    Clocks::of_chains([&run.chain], clocks, UTC_CLOCK)
}

/// The version of the program that wrote the run of `chain`, with its git commit where known; empty when the run does
/// not say.
fn version_of(chain: &Chain) -> String {
    let Some(run) = &chain.described().run else {
        return String::new();
    };
    let version = &run.producer.version.version;
    let mut text = format!("{}.{}.{}", version.major.0, version.minor.0, version.patch.0);
    if let Some(pre) = &version.pre {
        text = format!("{text}-{pre}");
    }
    if let Some(build) = &version.build {
        text = format!("{text}+{build}");
    }
    let commit = run.producer.git_sha.as_str();
    if commit.is_empty() {
        text
    } else {
        format!("{text} ({})", commit.get(..COMMIT_DIGITS).unwrap_or(commit))
    }
}

/// What `each` gives for every one of `items`, in their order, worked out by several threads at once.
///
/// At most [`READERS_MAX`] threads, and no more than the PC has cores. The calling thread is one of them, so a PC
/// that starts no other still gets every answer.
pub(crate) fn side_by_side<T: Sync, R: Send>(items: &[T], each: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let cores = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let threads = cores.min(READERS_MAX).min(items.len());
    let next = AtomicUsize::new(0);
    let work = || {
        let taken = iter::from_fn(|| {
            let at = next.fetch_add(1, Ordering::Relaxed);
            items.get(at).map(|item| (at, each(item)))
        });
        taken.collect::<Vec<_>>()
    };
    let mut done = thread::scope(|scope| {
        let started = (1..threads).map(|_| thread::Builder::new().spawn_scoped(scope, work));
        let others: Vec<_> = started.filter_map(Result::ok).collect();
        let mut done = work();
        for other in others {
            match other.join() {
                Ok(part) => done.extend(part),
                Err(panicked) => std::panic::resume_unwind(panicked),
            }
        }
        done
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, given)| given).collect()
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use exact_units::Millis;
    use logweaver::files::{Cut, Keep};
    use logweaver::{Producer, Setup};
    use logweaver_answer::{About, Window};
    use logweaver_marks::{Filter, Level, info};

    use super::*;
    use crate::filter;
    use crate::find::{Found, find_in, piece_files};

    /// A process logs into one project at a time, and the tests of a binary may run side by side.
    static LOGGING: Mutex<()> = Mutex::new(());

    /// Drains of a run [`write_runs`] makes, each of which ends in a new piece.
    const DRAINS: usize = 3;

    /// All of time from the epoch on.
    const EVER: Window = Window {
        from: Utc(0),
        to: Utc(i64::MAX),
    };

    /// Writes `runs` runs into `project`, one after the other, each over several pieces.
    fn write_runs(project: &Path, runs: usize) {
        let _one = LOGGING.lock().unwrap_or_else(PoisonError::into_inner);
        std::fs::create_dir_all(project.parent().unwrap()).unwrap();
        for _ in 0..runs {
            let setup = Setup::new(project, Producer::new("app", "app_package", "1.2.3"));
            let setup = setup
                .filter(Filter::up_to(Level::Info))
                .keep(Keep::EVERYTHING)
                .cut(Cut {
                    bytes_max: Some(Bytes::new(1)),
                    ..Cut::NEVER
                });
            let logging = setup.drain_every(Millis::new(1)).start().unwrap();
            for _ in 0..DRAINS {
                info!("made");
                logging.trim().unwrap();
            }
            logging.finish().unwrap();
        }
    }

    fn found(opens: &Opens, root: &Path, window: Window) -> Found {
        let filter = filter::Filter::new(&About::default());
        find_in(opens, &[root.to_owned()], "north", window, &filter)
    }

    /// The gaps other than where a log begins.
    fn failures(found: &Found) -> Vec<&Gap> {
        let failures = found.gaps.iter().filter(|gap| !matches!(gap, Gap::BeginsLater { .. }));
        failures.collect()
    }

    #[test]
    fn the_least_recently_used_is_let_go() {
        let mut recent = Recent::new(2);
        recent.put("a", 1);
        recent.put("b", 2);
        assert_eq!(recent.get("a"), Some(1));
        recent.put("c", 3);
        assert_eq!(
            (recent.get("a"), recent.get("b"), recent.get("c")),
            (Some(1), None, Some(3))
        );
        recent.put("a", 4);
        recent.put("d", 5);
        assert_eq!(
            (recent.get("a"), recent.get("c")),
            (Some(4), None),
            "a new value is a use"
        );
        assert_eq!((recent.held.len(), recent.by_turn.len()), (2, 2));
    }

    #[test]
    fn answers_worked_out_side_by_side_keep_the_order() {
        let items: Vec<u32> = (0..1_000).collect();
        assert_eq!(side_by_side(&items, |n| *n), items);
        assert_eq!(side_by_side(&[], |n: &u32| *n), Vec::<u32>::new());
    }

    #[test]
    fn a_piece_and_a_run_are_read_once_until_a_file_grows() {
        let folder = tempfile::tempdir().unwrap();
        let project = folder.path().join("log");
        write_runs(&project, 1);

        let opens = Opens::default();
        let pieces = piece_files(&project).unwrap();
        let newest = pieces.last().unwrap();
        let states = opens.states(&project, &pieces).unwrap();
        let id = *states.keys().next().unwrap();
        let (entries, run) = (opens.entries(newest), opens.run(id, &pieces).unwrap());
        assert!(run.last.is_some() && run.unfit.is_none());
        assert!(Arc::ptr_eq(&states, &opens.states(&project, &pieces).unwrap()));
        assert!(Arc::ptr_eq(&entries, &opens.entries(newest)));
        assert!(Arc::ptr_eq(&run, &opens.run(id, &pieces).unwrap()));

        let mut file = std::fs::OpenOptions::new().append(true).open(&newest.path).unwrap();
        file.write_all(&[0x5a; 100]).unwrap();
        drop(file);
        let grown = piece_files(&project).unwrap();
        assert_ne!(grown, pieces);
        assert!(entries.torn.is_none() && opens.entries(grown.last().unwrap()).torn.is_some());
        assert!(!Arc::ptr_eq(&run, &opens.run(id, &grown).unwrap()));
    }

    #[test]
    fn each_of_many_runs_is_opened_over_its_own_pieces_and_once() {
        const RUNS: usize = 20;
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("mailer/log");
        write_runs(&project, RUNS);
        let kept = piece_files(&project).unwrap();

        let opens = Opens::default();
        let all = found(&opens, root.path(), EVER);
        assert_eq!(failures(&all), Vec::<&Gap>::new());
        let runs = &all.logs.first().unwrap().runs;
        assert_eq!(runs.len(), RUNS);
        assert!(runs.is_sorted_by_key(|run| run.started), "in one order on every PC");
        for run in runs {
            assert!(run.has_beginning && run.last.is_some());
            let held = opens
                .kept()
                .runs
                .get(&(run.id, run.pieces.first().unwrap().path.clone()));
            let again = opens.run(run.id, &run.pieces).unwrap();
            assert!(Arc::ptr_eq(&held.unwrap(), &again), "opened once");
        }

        let read: usize = runs.iter().map(|run| run.pieces.len()).sum();
        // Neighbours share the piece one ends and the other begins in
        let own = kept.len() + 2 * RUNS;
        assert!(read <= own, "{read} pieces read, of {} kept", kept.len());

        assert_eq!(found(&opens, root.path(), EVER), all, "what is kept answers the same");
        let middle = runs.split_at(RUNS / 2).1.first().unwrap();
        let window = Window {
            from: middle.last.unwrap(),
            to: Utc(middle.last.unwrap().0 + 1),
        };
        let fresh = Opens::default();
        let near = found(&fresh, root.path(), window);
        assert!(near.logs.first().unwrap().runs.contains(middle));
        assert!(fresh.kept().runs.held.len() < RUNS, "the others stay closed");
    }

    #[test]
    fn a_run_whose_first_piece_is_trimmed_reads_from_the_next() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("mailer/log");
        write_runs(&project, 1);
        let listed = piece_files(&project).unwrap();
        let first = listed.first().unwrap();
        let whole = found(&Opens::default(), root.path(), EVER);
        let id = whole.logs.first().unwrap().runs.first().unwrap().id;
        std::fs::remove_file(&first.path).unwrap();

        // As when the program trims between the listing and the read
        let opens = Opens::default();
        let open = opens.run(id, &listed).unwrap();
        assert_eq!(open.gaps, [], "a trimmed piece is no gap");
        assert_eq!(open.pieces.first(), listed.get(1));
        assert!(open.last.is_some());

        let left = found(&opens, root.path(), EVER);
        assert_eq!(failures(&left), Vec::<&Gap>::new());
        let run = left.logs.first().unwrap().runs.first().unwrap();
        assert!(run.id == id && !run.has_beginning);
    }

    #[test]
    fn a_piece_removed_since_it_was_listed_is_no_gap() {
        let folder = tempfile::tempdir().unwrap();
        let piece = PieceFile {
            path: folder.path().join("00000000.wwt"),
            size: Bytes::new(1),
            written: None,
        };
        let opens = Opens::default();
        let entries = opens.entries(&piece);
        assert_eq!((entries.first, &entries.gaps), (None, &Vec::new()));
        let id = RunId {
            record: [1; 16],
            nonce: 1,
        };
        assert!(matches!(opens.run(id, &[piece]), Err(OpenError::Gone)));
    }

    #[test]
    fn an_error_without_the_right_names_the_right() {
        let denied = StoreError::Io {
            what: "open",
            path: PathBuf::from("/x"),
            error: io::Error::from(io::ErrorKind::PermissionDenied),
        };
        assert_eq!(
            unread(Path::new("/x"), &denied),
            Gap::NoRight {
                what: "/x".to_owned(),
                right: "read access".to_owned(),
            }
        );
        assert_eq!(
            unread(Path::new("/x"), &io::Error::other("torn")),
            Gap::Unreadable {
                what: "/x".to_owned(),
                why: "torn".to_owned(),
            },
            "a cause the text holds is not said twice"
        );
    }
}
