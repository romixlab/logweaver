//! The logs of a PC: the project folders under the standard places, and the runs in them a window touches.
//!
//! # Which pieces are opened
//!
//! A project's own entries say when each piece was cut and when each run began and closed. They are read piece by
//! piece from the newest, as far back as the runs of the window began; a run's records are read from its last pieces
//! alone. Labels and file times name no exact time: a label is a local calendar period, and a copy changes the time.
//! A file time only rules a project out, one last written an hour or more before the window.
//!
//! # A run without an end
//!
//! It is still written or its process is gone. The writer holds an exclusive `flock` on the newest piece, and the
//! kernel frees it with the process. A reader must not try that lock: even a shared one, held for a moment, sends a
//! program that starts then to its next project. `/proc/locks` names the holders without touching the file.
//!
//! It names a file by the device of its file system and its inode. On btrfs `stat` gives another device, one per
//! subvolume, so the device is taken from the file's mount in `/proc/self/mountinfo`. Two things are left: files of
//! two subvolumes of one btrfs may share an inode, so a killed run may read as running. And a holder in another PID
//! namespace may not be listed, so its run reads as killed.
//!
//! # A torn end
//!
//! A crash of the PC or damage leaves bytes at the end of a piece that are no block. The store reads what lies before
//! them and counts them as no damage, since a piece being written may end so too. They are a gap here, but for the
//! newest piece of a project a process writes.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use eventfull_core::{RunId, RunState};
use eventfull_store::StoreError;
use exact_units::{Bytes, Count, Nanos};
use logweaver::places::PROJECT;
use logweaver_answer::{About, Gap, Place, RunEnd, SourceKind, Utc, Window};

use crate::filter::Filter;
use crate::opens::{ENTRIES_MAX, OpenError, Opens, PieceFile, States, side_by_side, unread};
use crate::source::Begin;

/// Runs of one log read at most: the newest that touch the window.
const RUNS_MAX: usize = 1_000;

/// How much older than the window's start a project's last write has to be to rule it out: 1 hour. A file time is the
/// wall clock's, which may have been set back meanwhile.
const WRITTEN_SLACK: Nanos<i64> = Nanos::new(3_600 * 1_000_000_000);

/// A program's log: one project folder of piece files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Log {
    /// The program's unit name: the folder under the standard place.
    pub unit: String,
    /// The project folder: `ROOT/UNIT/log`, `ROOT/UNIT/log_1` and on.
    pub path: PathBuf,
    /// Its runs that touch the window, by start.
    pub runs: Vec<RunAt>,
    /// The time of the first record kept; `None` when no run dates it.
    pub begins: Option<Utc>,
}

/// A run of a log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunAt {
    /// Its id.
    pub id: RunId,
    /// When it started.
    pub started: Utc,
    /// Its last record's time; `None` when it has none.
    pub last: Option<Utc>,
    /// How it ended. A run without an end is [`RunEnd::Running`] while a process holds its project's lock.
    pub end: RunEnd,
    /// The program's version, with its git commit where known.
    pub version: String,
    /// The piece files from its beginning to its end, as they were listed.
    pub(crate) pieces: Vec<PieceFile>,
    /// The piece it began in is kept: what its first pieces count since the start, they count from 0.
    pub(crate) has_beginning: bool,
}

/// The logs found and what could not be read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The logs with a run in the window, by unit and path.
    pub logs: Vec<Log>,
    /// Folders and files that could not be read, and logs that begin after the window does.
    pub gaps: Vec<Gap>,
}

/// Finds the logs under `roots` ([`logweaver::places::Env::roots`]) with runs that touch `window`, of the units
/// `filter` lets through.
///
/// A root that holds piece files itself is the project of one unit, as a folder copied from another PC is.
///
/// It opens the pieces the window touches only, told by their names and times, and reads a project that a process
/// writes as it is now. A root that does not exist holds no log and is no gap. A folder that cannot be listed or a
/// damaged file is a gap ([`Gap::Unreadable`], [`Gap::NoRight`]), and the others are still found. A file removed while
/// this reads is no gap: a program trims its log at any time.
///
/// A program that begins after the window does is a gap once ([`Gap::BeginsLater`]), at the first record of all its
/// folders.
pub fn find(roots: &[PathBuf], host: &str, window: Window, filter: &Filter) -> Found {
    find_in(&Opens::default(), roots, host, window, filter)
}

/// [`find`], with what is opened taken from `opens` and kept in it.
///
/// Files are read side by side, one kind after the other: the projects' states, the entries of their pieces, the runs.
/// Each step gives its results in the order of its folders, so no answer depends on which file was read first.
pub(crate) fn find_in(opens: &Opens, roots: &[PathBuf], host: &str, window: Window, filter: &Filter) -> Found {
    let mut gaps = Vec::new();
    let listed = listed(roots, filter, &mut gaps);
    let looks = side_by_side(&listed, |(_, path)| Look::at(opens, path, window));

    let near = looks.iter().filter_map(Look::project);
    let near: Vec<&PieceFile> = near
        .flat_map(|project| project.near(window))
        .take(ENTRIES_MAX)
        .collect();
    side_by_side(&near, |piece| drop(opens.entries(piece)));

    let mut begins = BTreeMap::new();
    let mut read = Vec::new();
    for ((unit, path), look) in listed.into_iter().zip(looks) {
        let begun = match look {
            Look::Empty => continue,
            Look::Old => Begun::Before,
            Look::Unread(gap) => {
                gaps.push(*gap);
                Begun::Before
            }
            Look::Read(mut project) => {
                project.walk(opens, window, &mut gaps);
                let begun = project.begins.map_or(Begun::Before, Begun::At);
                let touching = project.touching(window, &path, &mut gaps);
                let begins = project.begins;
                read.push((unit.clone(), path, begins, touching));
                begun
            }
        };
        let earliest = begins.entry(unit).or_insert(begun);
        *earliest = begun.min(*earliest);
    }
    let late = begins.into_iter().filter_map(|(unit, begun)| {
        let at = begun.after(window.from)?;
        let place = log_place(host, &unit);
        Some(Gap::BeginsLater { place, at })
    });
    gaps.extend(late);

    let touching: Vec<(&Path, &Touching)> = read
        .iter()
        .flat_map(|(_, path, _, touching)| touching.iter().map(|run| (path.as_path(), run)))
        .collect();
    let mut runs = side_by_side(&touching, |(path, run)| run.read(opens, path, window)).into_iter();
    let mut logs = Vec::new();
    for (unit, path, begins, touching) in read {
        let mut kept = Vec::new();
        for (run, unread) in runs.by_ref().take(touching.len()) {
            kept.extend(run);
            gaps.extend(unread);
        }
        if !kept.is_empty() {
            logs.push(Log {
                unit,
                path,
                runs: kept,
                begins,
            });
        }
    }
    logs.sort_by(|a, b| (&a.unit, &a.path).cmp(&(&b.unit, &b.path)));
    Found {
        logs,
        gaps: each_once(gaps),
    }
}

/// `gaps` in their order, each once: two reads of a file name the same damage.
fn each_once(gaps: Vec<Gap>) -> Vec<Gap> {
    let mut told = Vec::new();
    for gap in gaps {
        if !told.contains(&gap) {
            told.push(gap);
        }
    }
    told
}

/// When a program's log begins, as far as one of its folders says.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Begun {
    /// Before the window, or at a time that is not known: nothing says that it begins later.
    Before,
    At(Utc),
}

impl Begun {
    /// The beginning, when it is known to lie after `from`.
    fn after(self, from: Utc) -> Option<Utc> {
        match self {
            Self::At(at) => Some(at).filter(|at| *at > from),
            Self::Before => None,
        }
    }
}

/// The place of all runs of the program `unit`.
fn log_place(host: &str, unit: &str) -> Place {
    Place {
        host: host.to_owned(),
        unit: unit.to_owned(),
        source: SourceKind::Run,
        run: String::new(),
    }
}

/// Where the log of each program under `roots` begins, by unit: at the first record of all its folders.
pub(crate) fn begins(opens: &Opens, roots: &[PathBuf], host: &str) -> Vec<Begin> {
    let mut gaps = Vec::new();
    let listed = listed(roots, &Filter::new(&About::default()), &mut gaps);
    let first = side_by_side(&listed, |(_, path)| {
        let pieces = piece_files(path).unwrap_or_default();
        pieces.iter().find_map(|piece| opens.entries(piece).first)
    });
    let mut earliest: BTreeMap<String, Utc> = BTreeMap::new();
    for ((unit, _), first) in listed.into_iter().zip(first) {
        if let Some(first) = first {
            let held = earliest.entry(unit).or_insert(first);
            *held = first.min(*held);
        }
    }
    let begin = |(unit, at): (String, Utc)| Begin {
        place: log_place(host, &unit),
        at,
    };
    earliest.into_iter().map(begin).collect()
}

/// The project folders under `roots` of the units `filter` lets through, each with its unit's name.
fn listed(roots: &[PathBuf], filter: &Filter, gaps: &mut Vec<Gap>) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    for root in roots {
        let copied = found_or_gap(root, copied_project(root), gaps);
        let copied = copied.filter(|unit| filter.unit(unit));
        found.extend(copied.map(|unit| (unit, root.clone())));
        let units = folders(root, gaps);
        let units = found_or_gap(root, units, gaps);
        for (unit, folder) in units.into_iter().filter(|(unit, _)| filter.unit(unit)) {
            let projects = unit_projects(&folder, gaps);
            let projects = found_or_gap(&folder, projects, gaps);
            found.extend(projects.into_iter().map(|path| (unit.clone(), path)));
        }
    }
    found
}

/// What `found` holds; nothing when `what` does not exist, and a gap too when it does not read.
fn found_or_gap<T: Default>(what: &Path, found: io::Result<T>, gaps: &mut Vec<Gap>) -> T {
    found.unwrap_or_else(|e| {
        if e.kind() != io::ErrorKind::NotFound {
            gaps.push(unread(what, &e));
        }
        T::default()
    })
}

/// The unit's name of the project whose pieces lie in `root` itself, as in a folder copied from another PC; `None` when
/// none do.
///
/// A folder `UNIT/log` keeps its unit's name, any other gives its own.
fn copied_project(root: &Path) -> io::Result<Option<String>> {
    if piece_files(root)?.is_empty() {
        return Ok(None);
    }
    // A name for `.` and `..` too
    let path = fs::canonicalize(root)?;
    let name = |path: &Path| Some(path.file_name()?.to_string_lossy().into_owned());
    let own = name(&path).unwrap_or_else(|| PROJECT.to_owned());
    let unit = if is_project(&own) {
        path.parent().and_then(name)
    } else {
        None
    };
    Ok(Some(unit.unwrap_or(own)))
}

/// The project folders under `root`, each with its unit's name, by unit and path; `root` itself when it holds the pieces
/// of a project.
///
/// A folder in it that cannot be looked at, such as a link that leads to itself, is left out; [`find`] names it.
///
/// # Errors
///
/// When a folder cannot be listed.
pub fn projects(root: &Path) -> io::Result<Vec<(String, PathBuf)>> {
    let mut left_out = Vec::new();
    let mut found: Vec<_> = copied_project(root)?
        .map(|unit| (unit, root.to_owned()))
        .into_iter()
        .collect();
    for (unit, folder) in folders(root, &mut left_out)? {
        let paths = unit_projects(&folder, &mut left_out)?;
        found.extend(paths.into_iter().map(|path| (unit.clone(), path)));
    }
    Ok(found)
}

/// The folders in `folder` by name, and a gap for each entry that cannot be looked at. A name that is not UTF-8 is
/// none a writer gives, so it is left out.
fn folders(folder: &Path, gaps: &mut Vec<Gap>) -> io::Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        match fs::metadata(&path) {
            Ok(meta) if meta.is_dir() => found.push((name, path)),
            Ok(_) => {}
            // Removed since it was listed, or a link to nothing
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => gaps.push(unread(&path, &e)),
        }
    }
    found.sort();
    Ok(found)
}

/// Whether a folder `name` in a unit's folder is a project.
fn is_project(name: &str) -> bool {
    name.strip_prefix(PROJECT)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['_', '-']))
}

/// The project folders in a unit's `folder`, by path: `log`, `log_1` and on, and `log-ID` of an instance.
fn unit_projects(folder: &Path, gaps: &mut Vec<Gap>) -> io::Result<Vec<PathBuf>> {
    let found = folders(folder, gaps)?.into_iter().filter(|(name, _)| is_project(name));
    Ok(found.map(|(_, path)| path).collect())
}

/// The piece files of the project in `folder`, the oldest first.
pub(crate) fn piece_files(folder: &Path) -> io::Result<Vec<PieceFile>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(seq) = entry.file_name().to_str().and_then(piece_seq) else {
            continue;
        };
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            // Trimmed since it was listed
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let since = meta.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        let piece = PieceFile {
            path: entry.path(),
            size: Bytes::new(meta.len()),
            written: since.and_then(|since| i64::try_from(since.as_nanos()).ok()).map(Utc),
        };
        found.push((seq, piece));
    }
    found.sort_by_key(|(seq, _)| *seq);
    Ok(found.into_iter().map(|(_, piece)| piece).collect())
}

/// The number of the piece file `name`: `SEQ.wwt` or `SEQ-LABEL.wwt`, eight digits or more. `None` for another file.
fn piece_seq(name: &str) -> Option<u64> {
    let stem = name.strip_suffix(".wwt")?;
    let digits = stem.split_once('-').map_or(stem, |(digits, _)| digits);
    let seq: u64 = digits.parse().ok()?;
    (format!("{seq:08}") == digits).then_some(seq)
}

/// What a project folder holds for a window.
enum Look {
    /// No piece.
    Empty,
    /// Pieces last written well before the window.
    Old,
    Unread(Box<Gap>),
    Read(Box<Project>),
}

impl Look {
    fn at(opens: &Opens, path: &Path, window: Window) -> Self {
        let read = Project::read(opens, path, window);
        read.unwrap_or_else(|e| match e {
            // Removed since it was listed
            ProjectError::List(e) if e.kind() == io::ErrorKind::NotFound => Self::Empty,
            ProjectError::List(e) => Self::Unread(Box::new(unread(path, &e))),
            ProjectError::State(e) => Self::Unread(Box::new(unread(path, &*e))),
        })
    }

    fn project(&self) -> Option<&Project> {
        match self {
            Self::Read(project) => Some(project),
            Self::Empty | Self::Old | Self::Unread(_) => None,
        }
    }
}

/// Why a project does not read.
enum ProjectError {
    /// Its folder could not be listed.
    List(io::Error),
    /// Its entries could not be read.
    State(Box<StoreError>),
}

/// What a project's entries say of its runs.
struct Project {
    /// Its piece files, the oldest first.
    pieces: Vec<PieceFile>,
    /// Its runs as they are now, those whose bytes were removed left out.
    states: Arc<States>,
    /// The runs whose beginning or end was met in the pieces read.
    met: BTreeMap<RunId, Met>,
    /// The start of the oldest piece whose entries were read.
    oldest: Option<Utc>,
    /// The start of the oldest piece kept.
    begins: Option<Utc>,
    /// Whether a process writes the project; why that is not known, else.
    written: io::Result<bool>,
}

/// Where and when a run began and closed: the place of the piece among those kept, and the time.
#[derive(Default)]
struct Met {
    began: Option<(usize, Utc)>,
    closed: Option<(usize, Utc)>,
}

/// The time before which a file must have been written to hold nothing of a window from `from`.
const fn long_before(from: Utc) -> Utc {
    Utc(from.0.saturating_sub(WRITTEN_SLACK.get()))
}

impl Project {
    /// Reads the states of the runs of the project at `path`, unless it was last written well before `window`.
    fn read(opens: &Opens, path: &Path, window: Window) -> Result<Look, ProjectError> {
        let pieces = piece_files(path).map_err(ProjectError::List)?;
        let Some(newest) = pieces.last() else {
            return Ok(Look::Empty);
        };
        // Asked before the state is read: a writer that ends in between has closed its run in that state
        let written = is_written(path);
        let is_old = newest.written.is_some_and(|at| at < long_before(window.from));
        if is_old && matches!(written, Ok(false)) {
            return Ok(Look::Old);
        }
        let states = opens
            .states(path, &pieces)
            .map_err(|e| ProjectError::State(Box::new(e)))?;
        let is_open = states.values().any(|run| !run.is_closed());
        let written = match written {
            // The writer may have cut a new piece, or started, since
            Ok(false) if is_open => is_written(path),
            written => written,
        };
        Ok(Look::Read(Box::new(Self {
            pieces,
            states,
            met: BTreeMap::new(),
            oldest: None,
            begins: None,
            written,
        })))
    }

    /// The pieces whose entries a walk to `window` most likely reads: those written since it began and the one before
    /// them, and the oldest. The walk decides; this only says what is worth reading ahead.
    fn near(&self, window: Window) -> impl Iterator<Item = &PieceFile> {
        let since = long_before(window.from);
        let is_before = |piece: &&PieceFile| piece.written.is_some_and(|at| at < since);
        let before = self.pieces.iter().take_while(is_before).count();
        let from = before.saturating_sub(1);
        self.pieces
            .iter()
            .take(from.min(1))
            .chain(self.pieces.iter().skip(from))
    }

    /// Takes the entries of the pieces from the newest back, as far as the runs that may touch `window` began; then
    /// the start of the oldest piece.
    fn walk(&mut self, opens: &Opens, window: Window, gaps: &mut Vec<Gap>) {
        for (at, piece) in self.pieces.iter().enumerate().rev() {
            let entries = opens.entries(piece);
            gaps.extend(entries.gaps.iter().cloned());
            let is_newest = at.saturating_add(1) == self.pieces.len();
            let torn = entries.torn.as_ref();
            gaps.extend(torn.filter(|_| !is_newest || self.is_left(&piece.path)).cloned());
            for (id, wall) in &entries.closed {
                // A run opened again closes again: its newest end counts
                let met = self.met.entry(*id).or_default();
                met.closed = met.closed.max(Some((at, *wall)));
            }
            for (id, wall) in &entries.began {
                self.met.entry(*id).or_default().began = Some((at, *wall));
            }
            self.oldest = entries.first.or(self.oldest);
            let before = entries.first.is_some_and(|first| first <= window.from);
            if before && !self.states.iter().any(|(id, run)| is_sought(self.met.get(id), run)) {
                break;
            }
        }
        // A piece that does not read dates nothing: the next one is the first kept
        self.begins = self.pieces.iter().find_map(|piece| {
            let entries = opens.entries(piece);
            gaps.extend(entries.gaps.iter().cloned());
            entries.first
        });
    }

    /// The runs whose entries say that they may touch `window`, by start; at most the newest [`RUNS_MAX`].
    fn touching(&self, window: Window, path: &Path, gaps: &mut Vec<Gap>) -> Vec<Touching> {
        let newest = self.states.iter().max_by_key(|(_, run)| run.opened).map(|(id, _)| *id);
        let last_piece = self.pieces.len().saturating_sub(1);
        let mut touching = Vec::new();
        for (id, state) in &*self.states {
            let met = self.met.get(id);
            if met.is_none() && state.is_closed() {
                // It closed in a piece before the window
                continue;
            }
            let began = met.and_then(|met| met.began);
            let closed = met.and_then(|met| met.closed);
            // The piece a run began in may be trimmed: what is kept of it then starts with the first piece
            let Some(started) = began.map(|(_, at)| at).or(self.oldest) else {
                continue;
            };
            let end = self.end(state, newest == Some(*id));
            let closed_at = closed.map(|(_, at)| at).filter(|_| end == RunEnd::Finished);
            if started >= window.to || closed_at.is_some_and(|at| at < window.from) {
                continue;
            }
            let first = began.map_or(0, |(at, _)| at);
            let last = closed.map_or(last_piece, |(at, _)| at);
            touching.push(Touching {
                id: *id,
                started,
                closed_at,
                end,
                pieces: self.pieces.get(first..=last).unwrap_or_default().to_vec(),
                has_beginning: began.is_some(),
            });
        }
        if let Err(error) = &self.written
            && touching.iter().any(|run| self.is_open(&run.id))
        {
            gaps.push(Gap::Unreadable {
                what: path.display().to_string(),
                why: format!("whether its last run is still written is not known, so it is given as killed: {error}"),
            });
        }
        touching.sort_by_key(|run| (run.started, run.id));
        let over = touching.len().saturating_sub(RUNS_MAX);
        if over > 0 {
            gaps.push(Gap::Cut {
                what: format!("runs of {}", path.display()),
                given: Count::new(u64::try_from(RUNS_MAX).unwrap_or(u64::MAX)),
                of: Some(Count::new(u64::try_from(touching.len()).unwrap_or(u64::MAX))),
            });
        }
        touching.split_off(over)
    }

    /// Whether no process writes `newest`, the project's newest piece. Where locks are not known, a run without an end
    /// may be written still.
    fn is_left(&self, newest: &Path) -> bool {
        match self.written {
            // Asked again: a program may have started since
            Ok(false) => newest
                .parent()
                .is_some_and(|folder| matches!(is_written(folder), Ok(false))),
            Ok(true) => false,
            Err(_) => self.states.values().all(RunState::is_closed),
        }
    }

    fn is_open(&self, id: &RunId) -> bool {
        self.states.get(id).is_some_and(|run| !run.is_closed())
    }

    /// How a run ended. Only the project's newest run can be written: a start closes those before it.
    fn end(&self, run: &RunState, is_newest: bool) -> RunEnd {
        if run.is_closed() {
            if run.ended_aborted() {
                RunEnd::Killed
            } else {
                RunEnd::Finished
            }
        } else if is_newest && matches!(self.written, Ok(true)) {
            RunEnd::Running
        } else {
            RunEnd::Killed
        }
    }
}

/// Whether the beginning of a run is still to be found: it is open, or its end was met.
fn is_sought(met: Option<&Met>, run: &RunState) -> bool {
    match met {
        Some(met) => met.began.is_none(),
        None => !run.is_closed(),
    }
}

/// A run that may touch a window, by the project's entries alone.
struct Touching {
    id: RunId,
    started: Utc,
    /// When it closed, for a run that finished.
    closed_at: Option<Utc>,
    end: RunEnd,
    /// The pieces from its beginning to its end.
    pieces: Vec<PieceFile>,
    /// The piece it began in is kept.
    has_beginning: bool,
}

impl Touching {
    /// The run when its records touch `window`, and what of it, in the project at `path`, does not read.
    ///
    /// Without a gap there is none when all its pieces were trimmed since they were listed.
    fn read(&self, opens: &Opens, path: &Path, window: Window) -> (Option<RunAt>, Vec<Gap>) {
        let mut run = RunAt {
            id: self.id,
            started: self.started,
            last: None,
            end: self.end,
            version: String::new(),
            pieces: self.pieces.clone(),
            has_beginning: self.has_beginning,
        };
        let gaps = match opens.run(self.id, &self.pieces) {
            Ok(open) => {
                run.last = open.last;
                run.version.clone_from(&open.version);
                run.has_beginning &= open.pieces.first() == self.pieces.first();
                run.pieces.clone_from(&open.pieces);
                open.gaps.clone()
            }
            Err(OpenError::Gone) => return (None, Vec::new()),
            Err(e) => vec![unread(path, &e)],
        };
        let until = run.last.max(self.closed_at).unwrap_or(run.started);
        // A run still written goes on, however long ago it logged
        let touches = run.end == RunEnd::Running || window.touches(run.started, until.max(run.started));
        (touches.then_some(run), gaps)
    }
}

/// Whether a process writes the project in `folder`: whether one holds the lock of its newest piece.
#[cfg(target_os = "linux")]
fn is_written(folder: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;

    let Some(newest) = piece_files(folder)?.pop() else {
        return Ok(false);
    };
    let path = newest.path.canonicalize()?;
    let inode = fs::metadata(&path)?.ino();
    let mounts = fs::read("/proc/self/mountinfo")?;
    let device = device_of(&String::from_utf8_lossy(&mounts), &path)
        .ok_or_else(|| io::Error::other("/proc/self/mountinfo names no mount of it"))?;
    let locks = fs::read("/proc/locks")?;
    Ok(is_locked(&String::from_utf8_lossy(&locks), device, inode))
}

/// Not known: only Linux lists the locks held.
#[cfg(not(target_os = "linux"))]
fn is_written(_folder: &Path) -> io::Result<bool> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// A device's major and minor number.
#[cfg(any(target_os = "linux", test))]
type Device = (u32, u32);

/// The device of the file system that holds `path`, by the text of `/proc/self/mountinfo`: that of the longest mount
/// point over it, the last one mounted there.
#[cfg(any(target_os = "linux", test))]
fn device_of(mounts: &str, path: &Path) -> Option<Device> {
    let over = mounts.lines().filter_map(|line| {
        // 59 33 0:30 /@home /home rw,noatime - btrfs /dev/sda1 rw
        let mut fields = line.split(' ').skip(2);
        let (major, minor) = fields.next()?.split_once(':')?;
        let point = unescaped(fields.nth(1)?);
        let device = (major.parse().ok()?, minor.parse().ok()?);
        path.starts_with(&point).then(|| (point.components().count(), device))
    });
    over.max_by_key(|(depth, _)| *depth).map(|(_, device)| device)
}

/// A path of `/proc/self/mountinfo`, where a space is written `\040`.
#[cfg(any(target_os = "linux", test))]
fn unescaped(field: &str) -> PathBuf {
    let mut parts = field.split('\\');
    let mut text = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let byte = part.get(..3).and_then(|digits| u8::from_str_radix(digits, 8).ok());
        if let (Some(byte), Some(rest)) = (byte, part.get(3..)) {
            text.push(char::from(byte));
            text.push_str(rest);
        } else {
            text.push('\\');
            text.push_str(part);
        }
    }
    PathBuf::from(text)
}

/// Whether a process holds an exclusive `flock` on the file `inode` of `device`, by the text of `/proc/locks`.
#[cfg(any(target_os = "linux", test))]
fn is_locked(locks: &str, device: Device, inode: u64) -> bool {
    locks.lines().any(|line| {
        // 1: FLOCK  ADVISORY  WRITE 234610 00:1e:126625366 0 EOF; one that waits has `->` before FLOCK
        let mut fields = line.split_whitespace().skip(1);
        let is_held = fields.next() == Some("FLOCK") && fields.nth(1) == Some("WRITE");
        let file = fields.nth(1).and_then(|file| {
            let mut parts = file.split(':');
            let major = u32::from_str_radix(parts.next()?, 16).ok()?;
            let minor = u32::from_str_radix(parts.next()?, 16).ok()?;
            Some(((major, minor), parts.next()?.parse::<u64>().ok()?))
        });
        is_held && file == Some((device, inode))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOUNTS: &str = "\
33 2 0:30 /@ / rw,noatime shared:1 - btrfs /dev/mapper/root rw,subvol=/@
59 33 0:31 /@home /home rw,noatime shared:30 - btrfs /dev/mapper/root rw
60 59 8:17 / /home/a\\040b rw shared:31 - ext4 /dev/sdb1 rw
61 33 0:40 / /srv rw - tmpfs tmpfs rw
62 61 0:41 / /srv rw - tmpfs tmpfs rw
cut short
";

    #[test]
    fn the_longest_mount_point_over_a_file_names_its_device() {
        let device = |path: &str| device_of(MOUNTS, Path::new(path));
        assert_eq!(device("/var/log/x"), Some((0, 30)));
        assert_eq!(device("/home/u/x"), Some((0, 31)));
        assert_eq!(
            device("/homes/x"),
            Some((0, 30)),
            "a name that starts alike is another folder"
        );
        assert_eq!(device("/home/a b/x"), Some((8, 17)), "a space is escaped");
        assert_eq!(device("/srv/x"), Some((0, 41)), "the last one mounted lies on top");
        assert_eq!(device_of("", Path::new("/x")), None);
    }

    #[test]
    fn an_escape_that_is_none_stays() {
        assert_eq!(unescaped("/a\\134b\\9"), Path::new("/a\\b\\9"));
    }

    #[test]
    fn only_a_held_exclusive_flock_of_the_file_counts() {
        let held = |line: &str| is_locked(line, (0, 0x1e), 77);
        assert!(held("1: FLOCK  ADVISORY  WRITE 234610 00:1e:77 0 EOF"));
        assert!(held("cut short\n12: FLOCK ADVISORY WRITE 0 00:1e:77 0 EOF\n"));
        for other in [
            "",
            "1: FLOCK  ADVISORY  READ 234610 00:1e:77 0 EOF",
            "1: POSIX  ADVISORY  WRITE 234610 00:1e:77 0 EOF",
            "1: -> FLOCK  ADVISORY  WRITE 234610 00:1e:77 0 EOF",
            "1: FLOCK  ADVISORY  WRITE 234610 00:1f:77 0 EOF",
            "1: FLOCK  ADVISORY  WRITE 234610 00:1e:78 0 EOF",
            "1: FLOCK  ADVISORY  WRITE 234610",
        ] {
            assert!(!held(other), "{other:?}");
        }
    }

    #[test]
    fn a_piece_file_is_told_by_its_number() {
        assert_eq!(piece_seq("00000003.wwt"), Some(3));
        assert_eq!(piece_seq("00000003-2026-12-12.wwt"), Some(3));
        assert_eq!(piece_seq("123456789-a.wwt"), Some(123_456_789));
        for other in ["3.wwt", "00000003", "00000003.tmp", "+0000003.wwt", "a.wwt", ".wwt"] {
            assert_eq!(piece_seq(other), None, "{other:?}");
        }
    }
}
