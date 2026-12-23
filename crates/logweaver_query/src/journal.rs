//! The systemd journal as a source of lines, read in place through `journalctl`.
//!
//! Its entries carry no field marks, so an asker with [`Sight::Plain`] sees the shape
//! of a message and the plain fields only: unit, priority, exit code and signal. This holds for systemd's own entries
//! too: a unit's description may name a person or hold a command line. What systemd says of a job or a result of a unit
//! is told from its fields instead.
//!
//! Who wrote an entry is told by its trusted fields alone, those that start with an underscore: journald sets them.
//! One of them, `_COMM`, a program can change, so it is shown to who sees private values only.
//!
//! # Lines
//!
//! | Entry | `place.unit` | `target` |
//! |---|---|---|
//! | systemd about a unit | that unit | [`SYSTEMD_TARGET`] |
//! | a dump of a crashed process | the unit it ran in | its identifier |
//! | the kernel, the audit log | `kernel`, `audit` | the same |
//! | a program in a unit | its unit, a user's unit first | its identifier |
//! | a program outside any | the file name of its program | its identifier |
//!
//! A unit's name stands without `.service`, so it equals the unit name of the program's runs. The identifier is a text
//! a program picks: a plain asker sees it only when it repeats the unit or the program's file name, else the unit. A
//! name with `::` in it is never a target here: those are modules, which only records have.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::ops::ControlFlow;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;

use exact_units::prefix::{Micro, Nano};
use exact_units::{Count, Micros, Nanos, Rounding};
use logweaver_answer::{About, Field, Gap, Kind, Line, Order, Place, RunEnd, Shown, Sight, SourceKind, Utc, Window};
use logweaver_core::{Level, Shape, Value};
use serde_json::{Map, Value as Json};

use crate::filter::Filter;
use crate::find::RunAt;
use crate::runs::RunSource;
use crate::source::{Begin, Each, Scan, Source};

/// The target of an entry systemd itself wrote about a unit.
pub const SYSTEMD_TARGET: &str = "systemd";

/// Bytes of one journal entry read at most; a longer one is given with its message cut.
const ENTRY_MAX: usize = 1 << 20;

/// The entries asked of an [`Export`]. All but the order narrows them: an export may give more, never fewer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick<'a> {
    /// When they were taken.
    pub window: Window,
    /// The units they are of or about; empty for all.
    pub units: &'a [String],
    /// The targets their lines have; empty for all. With units named an export may leave them out of account.
    pub targets: &'a [String],
    /// The least severe level.
    pub level: Option<Level>,
    /// In which order they come.
    pub order: Order,
}

/// Where journal entries come from: `journalctl`, or saved entries in a test.
pub trait Export {
    /// Hands each entry of `pick` to `each` as one line of `journalctl --output=json`, in the order asked for.
    ///
    /// # Errors
    ///
    /// When the journal cannot be read; the entries before were handed on.
    fn entries(&self, pick: Pick<'_>, each: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<(), ExportError>;

    /// The time of the oldest entry kept.
    ///
    /// # Errors
    ///
    /// When the journal cannot be read.
    fn begins(&self) -> Result<Option<Utc>, ExportError>;
}

/// Why the journal could not be read.
#[derive(Debug)]
pub enum ExportError {
    /// The user may not read the system's journal: they are in none of the groups that may.
    NoRight,
    /// `journalctl` could not be run or read from.
    Run(std::io::Error),
    /// `journalctl` ended with an error: the end of what it said.
    Failed(String),
}

impl fmt::Display for ExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRight => f.write_str("the system journal may not be read"),
            Self::Run(e) => write!(f, "journalctl could not be run: {e}"),
            Self::Failed(said) => write!(f, "journalctl failed: {said}"),
        }
    }
}

impl std::error::Error for ExportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Run(e) => Some(e),
            Self::NoRight | Self::Failed(_) => None,
        }
    }
}

/// The journal of this PC, read by running `journalctl` with arguments only, never through a shell.
///
/// The names of units are given as matches (`_SYSTEMD_UNIT=backupd.service`), so none can become an option or a
/// pattern.
///
/// Two readers that split a PC's journal, one of the system's and one of each user's, give each entry once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Journalctl {
    /// Every entry this process may read.
    #[default]
    All,
    /// The entries of system units and the kernel.
    System,
    /// The entries of this process's own user.
    User,
}

impl Journalctl {
    /// The command, with the argument that picks this part.
    fn command(self) -> Command {
        let mut command = journalctl();
        command.args(match self {
            Self::All => None,
            Self::System => Some("--system"),
            Self::User => Some("--user"),
        });
        command
    }
}

/// Units or targets named to `journalctl` at most; with more it gives every unit's entries, and the source picks.
const NAMES_MAX: usize = 64;

/// Bytes of a command's name the kernel keeps in `_COMM`.
const COMM_MAX: usize = 15;

/// Bytes of `journalctl`'s messages kept at most, the first.
const SAID_MAX: usize = 16 << 10;

/// What `journalctl` is asked to give of an entry: the fields [`Entry`] reads.
const FIELDS: &str = "--output-fields=MESSAGE,PRIORITY,SYSLOG_IDENTIFIER,_TRANSPORT,_PID,_COMM,_EXE,_SYSTEMD_UNIT,\
_SYSTEMD_USER_UNIT,UNIT,USER_UNIT,JOB_TYPE,JOB_RESULT,UNIT_RESULT,EXIT_CODE,EXIT_STATUS,COREDUMP_UNIT,\
COREDUMP_USER_UNIT,COREDUMP_SIGNAL,_AUDIT_TYPE_NAME,MESSAGE_ID";

/// The endings of unit names; a name without one is a service's.
const UNIT_ENDINGS: [&str; 11] = [
    ".service",
    ".socket",
    ".timer",
    ".mount",
    ".automount",
    ".swap",
    ".path",
    ".slice",
    ".scope",
    ".target",
    ".device",
];

impl Export for Journalctl {
    fn entries(&self, pick: Pick<'_>, each: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<(), ExportError> {
        match arguments(pick) {
            Some(args) => run(self.command().args(args), each),
            None => Ok(()),
        }
    }

    fn begins(&self) -> Result<Option<Utc>, ExportError> {
        let mut first = None;
        run(&mut self.command(), &mut |json| {
            first = Entry::read(json).map(|entry| entry.at);
            // A damaged entry does not date the journal: the next one does
            if first.is_some() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })?;
        Ok(first)
    }
}

/// `journalctl` as it is always run: entries as JSON, whole texts, its hints in English on its stderr.
fn journalctl() -> Command {
    let mut command = Command::new("journalctl");
    command
        .args(["--no-pager", "--output=json", "--all", FIELDS])
        .env("LC_ALL", "C")
        .env("SYSTEMD_COLORS", "0")
        .env("SYSTEMD_LOG_LEVEL", "info")
        .env("SYSTEMD_LOG_TARGET", "console");
    command
}

/// The arguments that pick the entries of `pick`, and maybe more; `None` when no entry can match.
fn arguments(pick: Pick<'_>) -> Option<Vec<String>> {
    // journald's clock starts at the epoch
    let from = pick.window.from.0.max(0);
    if pick.window.to.0 <= from {
        return None;
    }
    let micros = |at: i64, rounding| Nanos::new(at).to_saturating::<Micro, i64>(rounding).get();
    let mut args = vec![
        format!("--since=@{}us", micros(from, Rounding::Floor)),
        format!("--until=@{}us", micros(pick.window.to.0, Rounding::Ceil)),
    ];
    if pick.order == Order::Newest {
        args.push("--reverse".to_owned());
    }
    match pick.level {
        Some(Level::Error) => args.push("--priority=3".to_owned()),
        Some(Level::Warn) => args.push("--priority=4".to_owned()),
        // An entry without a priority is at info, and journalctl would leave it out
        _ => {}
    }
    for (place, matches) in groups(pick)?.into_iter().enumerate() {
        if place > 0 {
            args.push("+".to_owned());
        }
        args.extend(matches);
    }
    Some(args)
}

/// The matches that narrow the journal to `pick`: an entry has to pass all of one group. No group lets every entry
/// pass; `None` when no entry can.
fn groups(pick: Pick<'_>) -> Option<Vec<Vec<String>>> {
    // No name in the journal holds a zero byte, and no argument can
    let can_be = |name: &&String| !name.contains('\0');
    if !pick.units.is_empty() {
        if pick.units.len() > NAMES_MAX {
            return Some(Vec::new());
        }
        let of = if pick.targets.iter().all(|target| target == SYSTEMD_TARGET) && !pick.targets.is_empty() {
            about
        } else {
            matches
        };
        let found: Vec<_> = pick.units.iter().filter(can_be).flat_map(|unit| of(unit)).collect();
        return (!found.is_empty()).then_some(found);
    }
    let targets = || pick.targets.iter().map(|target| target.trim_end_matches("::"));
    if pick.targets.is_empty() || pick.targets.len() > NAMES_MAX || targets().any(str::is_empty) {
        return Some(Vec::new());
    }
    let mut found = Vec::new();
    for target in targets().filter(|target| !target.contains("::") && !target.contains('\0')) {
        if target == SYSTEMD_TARGET {
            found.push(vec!["_PID=1".to_owned()]);
            found.push(vec![
                "_COMM=systemd".to_owned(),
                "_SYSTEMD_USER_UNIT=init.scope".to_owned(),
            ]);
        } else {
            found.push(vec![format!("SYSLOG_IDENTIFIER={target}")]);
            found.extend(matches(target));
        }
    }
    (!found.is_empty()).then_some(found)
}

/// The name of `unit` with its ending.
fn full(unit: &str) -> String {
    if UNIT_ENDINGS.iter().any(|ending| unit.ends_with(ending)) {
        unit.to_owned()
    } else {
        format!("{unit}.service")
    }
}

/// The matches for what systemd says about `unit`: fields of one group are joined by "and".
fn about(unit: &str) -> Vec<Vec<String>> {
    let name = full(unit);
    vec![
        vec!["_PID=1".to_owned(), format!("UNIT={name}")],
        vec!["_COMM=systemd".to_owned(), format!("USER_UNIT={name}")],
    ]
}

/// The matches for the entries of `unit`, its own and those about it.
fn matches(unit: &str) -> Vec<Vec<String>> {
    if unit == KERNEL || unit == AUDIT {
        return vec![vec![format!("_TRANSPORT={unit}")]];
    }
    let name = full(unit);
    let mut found = about(unit);
    found.extend(
        [
            "_SYSTEMD_UNIT",
            "_SYSTEMD_USER_UNIT",
            "COREDUMP_UNIT",
            "COREDUMP_USER_UNIT",
        ]
        .map(|field| vec![format!("{field}={name}")]),
    );
    // A process outside any unit is named by its program, which starts with that name as its command's
    let mut command = unit.to_owned();
    command.truncate(unit.floor_char_boundary(COMM_MAX));
    found.push(vec![format!("_COMM={command}")]);
    found.push(vec![format!("_EXE=/usr/bin/{unit}")]);
    found
}

/// A child process that is ended and reaped when it goes out of scope.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        // Both do nothing for a child that was waited for
        let _ended = self.0.kill();
        let _reaped = self.0.wait();
    }
}

/// Runs `command` and hands each entry it writes to `each`; the child is ended when `each` breaks off.
fn run(command: &mut Command, each: &mut dyn FnMut(&str) -> ControlFlow<()>) -> Result<(), ExportError> {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(ExportError::Run)?;
    let mut child = Reaped(child);
    let (Some(out), Some(err)) = (child.0.stdout.take(), child.0.stderr.take()) else {
        return Err(ExportError::Run(io::Error::other("its output is not a pipe")));
    };
    // Read beside the entries: a full pipe would hold the child up
    let said = std::thread::Builder::new()
        .name("journalctl says".to_owned())
        .spawn(move || kept(err))
        .map_err(ExportError::Run)?;
    let read = hand_on(BufReader::with_capacity(1 << 16, out), each).map(|end| end.is_continue());
    let whole = matches!(read, Ok(true));
    if !whole {
        child.0.kill().map_err(ExportError::Run)?;
    }
    let status = child.0.wait().map_err(ExportError::Run)?;
    let said = said.join().unwrap_or_default();
    if let Err(error) = read {
        return Err(ExportError::Run(error));
    }
    // A child ended on purpose has no status of its own
    judge(&said, !whole || status.success())
}

/// The first [`SAID_MAX`] bytes of `said` as text; the rest is read and dropped, so its writer never waits.
fn kept(mut said: impl Read) -> String {
    let mut text = Vec::new();
    let room = u64::try_from(SAID_MAX).unwrap_or(u64::MAX);
    // What was read before an error still tells what happened
    let _read = said.by_ref().take(room).read_to_end(&mut text);
    let _dropped = io::copy(&mut said, &mut io::sink());
    String::from_utf8_lossy(&text).into_owned()
}

/// What the messages of `journalctl` and its end say about the entries it gave.
///
/// A user without the right gets the entries of their own journal and exit code 0: only a hint tells that the
/// system's are missing. Without a journal of their own there are no entries and an error.
fn judge(said: &str, success: bool) -> Result<(), ExportError> {
    let hidden = "you are currently not seeing messages from";
    let refused = "due to insufficient permissions";
    let lower = said.to_ascii_lowercase();
    if lower.contains(hidden) || lower.contains(refused) {
        return Err(ExportError::NoRight);
    }
    let passed_over: Vec<&str> = said.lines().filter(|line| line.contains("ignoring file")).collect();
    if !success {
        return Err(ExportError::Failed(said.trim().to_owned()));
    }
    if passed_over.is_empty() {
        Ok(())
    } else {
        Err(ExportError::Failed(passed_over.join("\n")))
    }
}

/// Hands each line of `out` that holds an entry to `each`, at most [`ENTRY_MAX`] bytes of it.
fn hand_on(mut out: impl BufRead, each: &mut dyn FnMut(&str) -> ControlFlow<()>) -> io::Result<ControlFlow<()>> {
    let room = u64::try_from(ENTRY_MAX).unwrap_or(u64::MAX);
    let mut line = Vec::new();
    loop {
        line.clear();
        if out.by_ref().take(room).read_until(b'\n', &mut line)? == 0 {
            return Ok(ControlFlow::Continue(()));
        }
        if line.len() >= ENTRY_MAX && !line.ends_with(b"\n") {
            line = cut(&line, &mut out)?;
        }
        // Without entries it says so in a line that is none
        if line.starts_with(b"{") && each(String::from_utf8_lossy(&line).trim_end()).is_break() {
            return Ok(ControlFlow::Break(()));
        }
    }
}

/// The entry that starts with `head` and goes on in `out` up to the line's end, its long values cut.
fn cut(head: &[u8], out: &mut impl BufRead) -> io::Result<Vec<u8>> {
    let mut cutter = Cutter::default();
    for &byte in head {
        cutter.feed(byte);
    }
    loop {
        let part = out.fill_buf()?;
        if part.is_empty() {
            return Ok(cutter.kept);
        }
        let end = part.iter().position(|&byte| byte == b'\n');
        let taken = end.unwrap_or(part.len());
        for &byte in part.iter().take(taken) {
            cutter.feed(byte);
        }
        // The line's end goes too
        out.consume(taken.saturating_add(usize::from(end.is_some())));
        if end.is_some() {
            return Ok(cutter.kept);
        }
    }
}

/// Cuts the long values of one JSON object while it is read, so that what is kept is JSON still.
///
/// A value may take half of the room that is left of [`ENTRY_MAX`]: the fields after a long one have room too. A cut
/// value ends in `…`.
#[derive(Default)]
struct Cutter {
    kept: Vec<u8>,
    at: At,
    /// Where the value being read has to end in `kept`.
    until: usize,
    /// The rest of the value is dropped.
    cutting: bool,
}

/// Where in a JSON object a [`Cutter`] is.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum At {
    /// Between values, or in a name's or a number's surroundings.
    #[default]
    Between,
    /// In a text.
    Text,
    /// In a text, behind a backslash.
    Escape,
    /// In the four digits of an escape: how many are left.
    Digits(u8),
    /// In an array, before its first element.
    Array,
    /// In an array of numbers: the bytes of a value that is no text.
    Numbers,
}

impl Cutter {
    fn keep(&mut self, bytes: &[u8]) {
        if self.kept.len().saturating_add(bytes.len()) <= ENTRY_MAX {
            self.kept.extend_from_slice(bytes);
        }
    }

    /// A value starts: it may take half of the room left.
    fn start(&mut self) {
        let left = ENTRY_MAX.saturating_sub(self.kept.len());
        self.until = self.kept.len().saturating_add(left / 2);
        self.cutting = false;
    }

    fn full(&self) -> bool {
        self.kept.len() >= self.until
    }

    fn feed(&mut self, byte: u8) {
        self.at = match self.at {
            At::Between | At::Array => self.outside(byte),
            At::Numbers => self.number(byte),
            At::Text => return self.text(byte),
            At::Escape if byte == b'u' => At::Digits(4),
            At::Escape | At::Digits(0 | 1) => At::Text,
            At::Digits(left) => At::Digits(left.saturating_sub(1)),
        };
        if !self.cutting {
            self.keep(&[byte]);
        }
    }

    fn outside(&mut self, byte: u8) -> At {
        match byte {
            b'"' => {
                self.start();
                At::Text
            }
            b'[' => {
                self.start();
                At::Array
            }
            b'0'..=b'9' if self.at == At::Array => At::Numbers,
            _ => At::Between,
        }
    }

    fn number(&mut self, byte: u8) -> At {
        if byte == b']' {
            if self.cutting {
                self.cutting = false;
                // The bytes of `…`
                self.keep(b",226,128,166");
            }
            return At::Between;
        }
        // Cut before a comma, never inside a number
        self.cutting |= byte == b',' && self.full();
        At::Numbers
    }

    fn text(&mut self, byte: u8) {
        if byte == b'"' {
            if self.cutting {
                self.keep("…".as_bytes());
            }
            self.cutting = false;
            self.at = At::Between;
        } else {
            // Cut before a character, never inside one
            let inside = byte & 0b1100_0000 == 0b1000_0000;
            self.cutting |= !inside && self.full();
            if byte == b'\\' {
                self.at = At::Escape;
            }
        }
        if !self.cutting {
            self.keep(&[byte]);
        }
    }
}

/// How long after a record's time its echo may reach the journal of a run that ended in order.
const ECHO_LAG: Nanos<i64> = Nanos::new(2_000_000_000);

/// The journal as a source.
#[derive(Clone, Debug)]
pub struct JournalSource<E> {
    host: String,
    export: E,
    /// The runs whose echoes are left out.
    runs: Option<RunSource>,
    /// Where the journal begins, asked once; `None` when it is empty or cannot be read.
    begins: OnceLock<Option<Utc>>,
}

impl<E: Export> JournalSource<E> {
    /// The journal `export` reads, of the PC named `host`.
    ///
    /// It asks once where the journal begins and keeps that, so a source is made for each question.
    pub fn new(host: impl Into<String>, export: E) -> Self {
        Self {
            host: host.into(),
            export,
            runs: None,
            begins: OnceLock::new(),
        }
    }

    /// The time of the oldest entry kept.
    fn first(&self) -> Option<Utc> {
        // A journal that cannot be read is a gap of the scan
        *self.begins.get_or_init(|| self.export.begins().ok().flatten())
    }

    /// Leaves out the entries that repeat a record of one of `runs`. It shares what `runs` opens, so a question opens a run once.
    ///
    /// Without it every entry is given: nothing tells that a run holds the record of an echo.
    pub fn with_runs(mut self, runs: &RunSource) -> Self {
        self.runs = Some(runs.clone());
        self
    }

    /// The runs of the programs `filter` lets through that touch `window`, by unit.
    fn runs_in(&self, window: Window, filter: &Filter) -> BTreeMap<String, Vec<RunAt>> {
        let mut runs: BTreeMap<String, Vec<RunAt>> = BTreeMap::new();
        let Some(source) = &self.runs else {
            return runs;
        };
        let window = Window {
            from: Utc(window.from.0.saturating_sub(ECHO_LAG.get())),
            to: window.to,
        };
        // What could not be read is a gap of the runs' source
        for log in source.found(window, filter).logs {
            runs.entry(log.unit).or_default().extend(log.runs);
        }
        runs
    }

    /// The journal's place: all its units.
    fn place(&self) -> Place {
        Place {
            host: self.host.clone(),
            unit: String::new(),
            source: SourceKind::Journal,
            run: String::new(),
        }
    }
}

/// Whether `run` holds the record whose echo the journal took at `at`.
fn holds(run: &RunAt, at: Utc) -> bool {
    let last = run.last.unwrap_or(run.started);
    let until = match run.end {
        RunEnd::Running => return run.started <= at,
        RunEnd::Finished => last.0.saturating_add(ECHO_LAG.get()),
        // The last records of a killed run may stand in the journal alone
        RunEnd::Killed | RunEnd::Unknown(_) => last.0,
    };
    run.started <= at && at.0 <= until
}

/// `about` with its units named as the journal's lines name them.
fn named(about: &About) -> About {
    let mut about = about.clone();
    for unit in &mut about.units {
        *unit = short(unit).to_owned();
    }
    about
}

/// What a scan met beside the lines it gave.
#[derive(Default)]
struct Met {
    read: u64,
    damaged: u64,
    cut: bool,
}

impl Met {
    fn gaps(&self, gaps: &mut Vec<Gap>) {
        if self.cut {
            gaps.push(Gap::Cut {
                what: "records of the journal read".to_owned(),
                given: Count::new(self.read),
                of: None,
            });
        }
        if self.damaged > 0 {
            gaps.push(Gap::Unreadable {
                what: JOURNAL.to_owned(),
                why: format!("{} of its entries are damaged", self.damaged),
            });
        }
    }
}

/// How a gap names the journal.
const JOURNAL: &str = "the system journal";

/// The gap of an export that failed, as an asker with `sight` sees it.
fn failed(error: &ExportError, sight: Sight) -> Gap {
    match error {
        ExportError::NoRight => Gap::NoRight {
            what: JOURNAL.to_owned(),
            right: "the group systemd-journal".to_owned(),
        },
        // What it said names files
        ExportError::Failed(said) if sight == Sight::Plain => Gap::Unreadable {
            what: JOURNAL.to_owned(),
            why: format!("journalctl failed: {}", shape(said)),
        },
        ExportError::Run(_) | ExportError::Failed(_) => Gap::Unreadable {
            what: JOURNAL.to_owned(),
            why: error.to_string(),
        },
    }
}

impl<E: Export> Source for JournalSource<E> {
    /// The entries of the window as lines. An entry logweaver's own echo wrote is left out: its record is in the run.
    ///
    /// It is left out only when a run that [`JournalSource::with_runs`] finds covers its time. The same text at the
    /// same priority from another process of the unit is left out too: no field tells the two apart.
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap> {
        // An entry belongs to no trace
        if scan.about.trace.is_some() {
            return Vec::new();
        }
        let about = named(scan.about);
        let filter = Filter::new(&about);
        let mut runs = None;
        let mut met = Met::default();
        let pick = Pick {
            window: scan.window,
            units: &about.units,
            targets: &about.targets,
            level: about.level,
            order: scan.order,
        };
        let done = self.export.entries(pick, &mut |json| {
            if met.read >= scan.read_max.get() {
                met.cut = true;
                return ControlFlow::Break(());
            }
            met.read = met.read.saturating_add(1);
            let Some(entry) = Entry::read(json) else {
                met.damaged = met.damaged.saturating_add(1);
                return ControlFlow::Continue(());
            };
            let wanted = scan.window.holds(entry.at) && about.level.is_none_or(|max| entry.level <= max);
            if !wanted || !filter.unit(&entry.unit) {
                return ControlFlow::Continue(());
            }
            if entry.is_echo() {
                let runs = runs.get_or_insert_with(|| self.runs_in(scan.window, &filter));
                let of_unit = runs.get(&entry.unit);
                if of_unit.is_some_and(|runs| runs.iter().any(|run| holds(run, entry.at))) {
                    return ControlFlow::Continue(());
                }
            }
            match entry.line(&self.host, scan.sight).passed(&filter) {
                Some(line) => each(line),
                None => ControlFlow::Continue(()),
            }
        });
        let mut gaps = Vec::new();
        met.gaps(&mut gaps);
        if let Err(error) = &done {
            gaps.push(failed(error, scan.sight));
        }
        if let Some(at) = self.first()
            && scan.window.from < at
        {
            gaps.push(Gap::BeginsLater {
                place: self.place(),
                at,
            });
        }
        gaps
    }

    /// An entry belongs to no trace, and its fields are the journal's own.
    fn has_links(&self) -> bool {
        false
    }

    /// The journal's first entry kept. Its place has an empty unit: the journal begins for all units at once.
    fn begins(&self) -> Vec<Begin> {
        let begin = self.first().map(|at| Begin {
            place: self.place(),
            at,
        });
        begin.into_iter().collect()
    }
}

/// The unit of the kernel's entries, as their transport names it.
const KERNEL: &str = "kernel";

/// The unit of the audit log's entries, as their transport names it.
const AUDIT: &str = "audit";

/// The fields systemd gives an entry about a unit that a line keeps, each with its name there.
const UNIT_FIELDS: [(&str, &str); 4] = [
    ("JOB_TYPE", "job_type"),
    ("JOB_RESULT", "job_result"),
    ("EXIT_CODE", "exit_code"),
    ("EXIT_STATUS", "exit_status"),
];

/// The `MESSAGE_ID` of systemd's word that a unit ended with success, which comes without a `UNIT_RESULT`.
const ENDED_WELL: &str = "7ad2d189f7e94e70a38c781354912448";

/// The unit result of [`ENDED_WELL`].
const SUCCESS: &str = "success";

/// Whether lines of `kind` from `source` may have different texts: their texts are hidden, and the kind is their
/// length.
pub(crate) fn may_mix(kind: &Kind, source: SourceKind) -> bool {
    source == SourceKind::Journal && kind.text.starts_with("<text, ") && kind.text.ends_with('>')
}

/// The gap of an answer that counts lines of a kind that [`may_mix`].
pub(crate) fn mixed() -> Gap {
    Gap::Unreadable {
        what: "the texts of the system journal".to_owned(),
        why: "they are hidden, so different texts of one program and one length count as one kind".to_owned(),
    }
}

/// A unit's name as a line has it: without the ending of a service.
fn short(unit: &str) -> &str {
    unit.strip_suffix(".service").unwrap_or(unit)
}

/// The level of a syslog priority; an entry without one is at info.
fn level(priority: Option<u8>) -> Level {
    match priority {
        Some(0..=3) => Level::Error,
        Some(4) => Level::Warn,
        Some(7) => Level::Debug,
        _ => Level::Info,
    }
}

/// `text` with `#` in place of each number: digits, and the points between them.
fn numbered(text: &str) -> String {
    let mut kind = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut number = false;
    while let Some(c) = chars.next() {
        let digit = c.is_ascii_digit();
        let point = number && c == '.' && chars.peek().is_some_and(char::is_ascii_digit);
        if digit && !number {
            kind.push('#');
        } else if !digit && !point {
            kind.push(c);
        }
        number = digit || point;
    }
    kind
}

/// The text of a field's value: `journalctl` writes one that is no UTF-8 as an array of bytes, several values of one
/// field as an array of them, and one it finds too large as null.
fn text(value: &Json) -> Option<Cow<'_, str>> {
    match value {
        Json::String(text) => Some(Cow::Borrowed(text)),
        Json::Array(items) if items.iter().all(Json::is_number) => {
            let byte = |item: &Json| item.as_u64().and_then(|b| u8::try_from(b).ok());
            let bytes: Vec<u8> = items.iter().map(byte).collect::<Option<_>>()?;
            Some(Cow::Owned(String::from_utf8_lossy(&bytes).into_owned()))
        }
        Json::Array(items) => {
            let texts: Vec<_> = items
                .iter()
                .filter(|item| !item.as_array().is_some_and(|inner| inner.iter().any(Json::is_array)))
                .filter_map(text)
                .collect();
            (!texts.is_empty()).then(|| Cow::Owned(texts.join("\n")))
        }
        _ => None,
    }
}

/// An entry read, before it is known who asks.
struct Entry {
    fields: Map<String, Json>,
    at: Utc,
    priority: Option<u8>,
    level: Level,
    /// Its unit as a line names it.
    unit: String,
    /// systemd itself wrote it about its unit.
    systemd: bool,
}

/// A line, and whether its message stands there as its shape.
struct Seen {
    line: Line,
    hidden: bool,
}

impl Seen {
    /// The line when it passes `filter`. A shape is no text a question can match.
    fn passed(self, filter: &Filter) -> Option<Line> {
        let Self { mut line, hidden } = self;
        if !hidden {
            return filter.line(&line).then_some(line);
        }
        let message = std::mem::take(&mut line.message);
        let passes = filter.line(&line);
        line.message = message;
        passes.then_some(line)
    }
}

impl Entry {
    /// The entry `json` holds; `None` when it is no JSON object with a time.
    fn read(json: &str) -> Option<Self> {
        let fields: Map<String, Json> = serde_json::from_str(json).ok()?;
        let taken: i64 = word(&fields, "__REALTIME_TIMESTAMP")?.parse().ok()?;
        let at = Utc(Micros::new(taken).to::<Nano, i64>()?.get());
        let priority = word(&fields, "PRIORITY")
            .and_then(|p| p.parse::<u8>().ok())
            .filter(|p| *p <= 7);
        let level = level(priority);
        let about = about_unit(&fields, level);
        let unit = about.or_else(|| own_unit(&fields)).map(short).unwrap_or_default();
        Some(Self {
            at,
            priority,
            level,
            unit: unit.to_owned(),
            systemd: about.is_some(),
            fields,
        })
    }

    fn word(&self, name: &str) -> Option<&str> {
        word(&self.fields, name)
    }

    /// Whether it reads as logweaver's echo writes a record: `INFO app::units: unit 7 overdue`, from a stdout, at the
    /// priority of its level or at journald's for a line that names none.
    fn is_echo(&self) -> bool {
        let Some((level, rest)) = self.word("MESSAGE").and_then(|m| m.split_once(' ')) else {
            return false;
        };
        let target = rest.split_once(':').map(|_| rest.split(' ').next().unwrap_or_default());
        let Some(level) = Level::ALL.iter().find(|l| l.as_str() == level) else {
            return false;
        };
        let theirs = match level {
            Level::Error => 3,
            Level::Warn => 4,
            Level::Info => 6,
            _ => 7,
        };
        self.word("_TRANSPORT") == Some("stdout")
            && self.priority.is_some_and(|p| p == 6 || p == theirs)
            && target.is_some_and(|t| t.len() > 1 && t.ends_with(':'))
    }

    /// The program's name for itself, as an asker with `sight` sees it.
    ///
    /// A program picks its identifier and its command's name: a plain asker sees the first when it repeats a trusted
    /// name, else the unit, and never the second.
    fn target(&self, sight: Sight) -> &str {
        if self.systemd {
            return SYSTEMD_TARGET;
        }
        let private = sight == Sight::Private;
        let known = |name: &str| name == self.unit || Some(name) == program(&self.fields);
        let claimed = self.word("SYSLOG_IDENTIFIER").filter(|name| private || known(name));
        let command = self.word("_COMM").filter(|_| private);
        // Only what systemd wrote about a unit has its target, and only a record that of a module
        [claimed, command, Some(self.unit.as_str())]
            .into_iter()
            .flatten()
            .find(|name| *name != SYSTEMD_TARGET && !name.contains("::"))
            .unwrap_or_default()
    }

    /// The result of its unit, when systemd tells one.
    fn unit_result(&self) -> Option<&str> {
        let well = || self.word("MESSAGE_ID").filter(|id| *id == ENDED_WELL).map(|_| SUCCESS);
        self.word("UNIT_RESULT").or_else(well)
    }

    /// What systemd says about its unit, told from fields that hold its own words only; `None` when they say nothing.
    fn told(&self) -> Option<String> {
        if !self.systemd {
            return None;
        }
        let unit = &self.unit;
        if let Some(result) = self.unit_result() {
            let ended = if result == SUCCESS { "ended" } else { "failed" };
            return Some(format!("{unit} {ended}: {result}"));
        }
        let job = self.word("JOB_TYPE")?;
        Some(match self.word("JOB_RESULT") {
            Some(result) => format!("{job} of {unit}: {result}"),
            None => format!("{job} of {unit} begins"),
        })
    }

    /// The plain fields.
    fn shown(&self) -> Vec<Field> {
        let mut shown = Vec::new();
        let mut show = |name: &str, value: String| {
            shown.push(Field {
                name: name.to_owned(),
                value: Shown::Value(value),
            });
        };
        if let Some(priority) = self.priority {
            show("priority", priority.to_string());
        }
        if self.systemd {
            for (theirs, ours) in UNIT_FIELDS {
                if let Some(value) = self.word(theirs) {
                    show(ours, value.to_owned());
                }
            }
            if let Some(result) = self.unit_result() {
                show("unit_result", result.to_owned());
            }
        }
        let signal = self.word("COREDUMP_SIGNAL").and_then(|s| s.parse::<u8>().ok());
        if let Some(signal) = signal.filter(|_| dumped(&self.fields)) {
            show("signal", signal.to_string());
        }
        if let Some(kind) = self.word("_AUDIT_TYPE_NAME") {
            show("audit", kind.to_owned());
        }
        shown
    }

    /// The line of the entry on `host`, as an asker with `sight` sees it.
    fn line(&self, host: &str, sight: Sight) -> Seen {
        let told = self.told().filter(|_| sight != Sight::Private);
        let (kind, message, hidden) = match self.fields.get("MESSAGE") {
            _ if told.is_some() => {
                let told = told.unwrap_or_default();
                (numbered(&told), told, false)
            }
            // Not even the journal's reader has it
            Some(Json::Null) => (TOO_LARGE.to_owned(), TOO_LARGE.to_owned(), true),
            value => {
                let message = value.and_then(text).unwrap_or_default();
                let kind = numbered(&message);
                if sight == Sight::Private {
                    (kind, message.into_owned(), false)
                } else {
                    // The length without the numbers: equal for repeats, and it tells no more than the shape
                    (shape(&kind), shape(&message), true)
                }
            }
        };
        let line = Line {
            at: self.at,
            error: None,
            place: Place {
                host: host.to_owned(),
                unit: self.unit.clone(),
                source: SourceKind::Journal,
                run: String::new(),
            },
            level: self.level,
            target: self.target(sight).to_owned(),
            kind,
            message,
            fields: self.shown(),
            thread: String::new(),
            trace: None,
            span: None,
            parent: None,
            elapsed: None,
            repeats: None,
        };
        Seen { line, hidden }
    }
}

/// What stands for a message `journalctl` left out for its length.
const TOO_LARGE: &str = "<text, too large>";

/// What a plain asker sees of `text`.
fn shape(text: &str) -> String {
    Shape::of(Value::Str(text)).to_string()
}

/// The value of field `name` when it is one text.
fn word<'a>(fields: &'a Map<String, Json>, name: &str) -> Option<&'a str> {
    fields.get(name)?.as_str()
}

/// The unit the entry is about, when systemd itself wrote it: the system's, which is process 1, or a user's, which
/// runs in the scope `init.scope` of its `user@` service.
///
/// Its debug entries quote command lines, so they count as any program's.
fn about_unit(fields: &Map<String, Json>, level: Level) -> Option<&str> {
    let of = |name| word(fields, name);
    if level >= Level::Debug {
        return None;
    }
    if of("_PID") == Some("1") {
        return of("UNIT");
    }
    let manager = of("_COMM") == Some("systemd")
        && of("_SYSTEMD_USER_UNIT") == Some("init.scope")
        && of("_SYSTEMD_UNIT").is_some_and(|unit| unit.starts_with("user@"))
        && of("_EXE").is_none_or(|exe| exe.ends_with("/systemd"));
    if manager { of("USER_UNIT") } else { None }
}

/// Whether systemd's dump handler wrote the entry.
fn dumped(fields: &Map<String, Json>) -> bool {
    word(fields, "_SYSTEMD_UNIT").is_some_and(|unit| unit.starts_with("systemd-coredump@"))
}

/// The unit of the process an entry is from: of the one that crashed, for a dump; a user's unit before the system's
/// that holds it. A process outside any unit is named by its program's file: it can change its command's name.
fn own_unit(fields: &Map<String, Json>) -> Option<&str> {
    let of = |name| word(fields, name);
    let crashed = if dumped(fields) {
        of("COREDUMP_USER_UNIT").or(of("COREDUMP_UNIT"))
    } else {
        None
    };
    crashed
        .or(of("_SYSTEMD_USER_UNIT"))
        .or(of("_SYSTEMD_UNIT"))
        .or(of("_TRANSPORT").filter(|t| matches!(*t, KERNEL | AUDIT)))
        .or(program(fields))
}

/// The file name of the program that wrote the entry.
fn program(fields: &Map<String, Json>) -> Option<&str> {
    word(fields, "_EXE")?.rsplit('/').next()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `run` gives of a stream of entries.
    fn handed(out: &[u8]) -> Vec<String> {
        let mut seen = Vec::new();
        let end = hand_on(out, &mut |json| {
            seen.push(json.to_owned());
            ControlFlow::Continue(())
        });
        assert!(matches!(end, Ok(ControlFlow::Continue(()))));
        seen
    }

    fn window(from: i64, to: i64) -> Window {
        Window {
            from: Utc(from),
            to: Utc(to),
        }
    }

    /// Everything in `window`, the oldest first.
    fn all(window: Window) -> Pick<'static> {
        Pick {
            window,
            units: &[],
            targets: &[],
            level: None,
            order: Order::Oldest,
        }
    }

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[test]
    fn a_part_of_the_journal_is_picked_by_its_argument() {
        let whose = |part: Journalctl| -> Vec<String> {
            let command = part.command();
            let args = command.get_args().filter_map(|arg| arg.to_str());
            args.filter(|arg| ["--system", "--user"].contains(arg))
                .map(str::to_owned)
                .collect()
        };
        assert_eq!(whose(Journalctl::All), Vec::<String>::new());
        assert_eq!(whose(Journalctl::System), ["--system"]);
        assert_eq!(whose(Journalctl::User), ["--user"]);
    }

    #[test]
    fn a_units_name_is_only_ever_a_match() {
        let names = owned(&["--file=/etc/passwd", "-u", "*", "+", "$(id)", "a b; c"]);
        let units = Pick {
            units: &names,
            ..all(window(0, 5_000))
        };
        let args = arguments(units).unwrap();
        assert_eq!(args.iter().filter(|arg| arg.starts_with('-')).count(), 2, "{args:?}");
        assert!(
            args.iter()
                .skip(2)
                .all(|arg| arg == "+" || arg.split_once('=').is_some_and(|(field, _)| !field.contains('-'))),
            "{args:?}"
        );
        assert!(args.contains(&"_SYSTEMD_UNIT=--file=/etc/passwd.service".to_owned()));
        assert!(args.contains(&"_SYSTEMD_USER_UNIT=*.service".to_owned()));
        let targets = Pick {
            targets: &names,
            ..all(window(0, 5_000))
        };
        let args = arguments(targets).unwrap();
        assert_eq!(args.iter().filter(|arg| arg.starts_with('-')).count(), 2, "{args:?}");
    }

    #[test]
    fn a_window_is_given_in_whole_microseconds_around_it() {
        let args = arguments(Pick {
            order: Order::Newest,
            ..all(window(1_500, 2_001))
        })
        .unwrap();
        assert_eq!(args, ["--since=@1us", "--until=@3us", "--reverse"]);
        let args = arguments(all(window(i64::MIN, i64::MAX))).unwrap();
        assert_eq!(args.first().unwrap(), "--since=@0us");
    }

    #[test]
    fn only_a_level_every_entry_of_which_has_a_priority_is_given() {
        let priority = |level| {
            let args = arguments(Pick {
                level,
                ..all(window(0, 1))
            })
            .unwrap();
            args.into_iter().find(|arg| arg.starts_with("--priority"))
        };
        assert_eq!(priority(Some(Level::Error)).as_deref(), Some("--priority=3"));
        assert_eq!(priority(Some(Level::Warn)).as_deref(), Some("--priority=4"));
        for level in [None, Some(Level::Info), Some(Level::Debug), Some(Level::Trace)] {
            assert_eq!(priority(level), None, "{level:?}");
        }
    }

    #[test]
    fn a_window_no_entry_can_lie_in_runs_nothing() {
        assert_eq!(arguments(all(window(5, 5))), None);
        assert_eq!(arguments(all(window(-9, -1))), None);
        let units = owned(&["a\0b"]);
        let pick = Pick {
            units: &units,
            ..all(window(0, 5))
        };
        assert_eq!(arguments(pick), None);
    }

    /// The matches for `targets`.
    fn of_targets(targets: &[&str]) -> Option<Vec<Vec<String>>> {
        groups(Pick {
            targets: &owned(targets),
            ..all(window(0, 1))
        })
    }

    #[test]
    fn systemds_own_entries_are_picked_by_journalctl() {
        let own = [
            owned(&["_PID=1"]),
            owned(&["_COMM=systemd", "_SYSTEMD_USER_UNIT=init.scope"]),
        ];
        assert_eq!(of_targets(&["systemd"]).unwrap(), own);
        let units = owned(&["mailer"]);
        let targets = owned(&["systemd"]);
        let of_unit = groups(Pick {
            units: &units,
            targets: &targets,
            ..all(window(0, 1))
        });
        assert_eq!(
            of_unit.unwrap(),
            [
                owned(&["_PID=1", "UNIT=mailer.service"]),
                owned(&["_COMM=systemd", "USER_UNIT=mailer.service"]),
            ]
        );
    }

    #[test]
    fn a_target_is_picked_by_every_field_that_may_give_it() {
        let found = of_targets(&["a-long-name-of-a-program"]).unwrap();
        for group in [
            "SYSLOG_IDENTIFIER=a-long-name-of-a-program",
            "_SYSTEMD_UNIT=a-long-name-of-a-program.service",
            "_COMM=a-long-name-of-",
        ] {
            assert!(found.contains(&owned(&[group])), "{group}: {found:?}");
        }
        assert_eq!(of_targets(&["mail::send"]), None, "no entry has a module's target");
        assert_eq!(of_targets(&["mail", "::"]).unwrap(), [[""; 0]; 0], "every target");
    }

    #[test]
    fn more_units_than_can_be_named_ask_for_all() {
        let units: Vec<String> = (0..=NAMES_MAX).map(|n| format!("unit{n}")).collect();
        let pick = Pick {
            units: &units,
            ..all(window(0, 1))
        };
        assert_eq!(arguments(pick).unwrap().len(), 2);
    }

    #[test]
    fn a_unit_with_an_ending_keeps_it_and_the_kernel_is_a_transport() {
        assert!(matches("prune.timer").contains(&owned(&["_SYSTEMD_UNIT=prune.timer"])));
        assert_eq!(matches("kernel"), [owned(&["_TRANSPORT=kernel"])]);
    }

    #[test]
    fn a_hint_with_a_good_exit_is_a_missing_right() {
        let hint = "Hint: You are currently not seeing messages from other users and the system.\n";
        assert!(matches!(judge(hint, true), Err(ExportError::NoRight)));
        let refused = "No journal files were opened due to insufficient permissions.\n";
        assert!(matches!(judge(refused, false), Err(ExportError::NoRight)));
    }

    #[test]
    fn what_journalctl_says_decides_over_its_exit() {
        assert!(matches!(judge("", true), Ok(())));
        assert!(matches!(judge("a note\n", true), Ok(())));
        let damaged = "Journal file a.journal is truncated, ignoring file.\n";
        assert!(matches!(judge(damaged, true), Err(ExportError::Failed(said)) if said == damaged.trim()));
        assert!(matches!(judge("bad\n", false), Err(ExportError::Failed(said)) if said == "bad"));
    }

    #[test]
    fn no_more_is_kept_of_what_it_says_than_the_limit() {
        let said = vec![b'x'; SAID_MAX * 3];
        assert_eq!(kept(said.as_slice()).len(), SAID_MAX);
    }

    #[test]
    fn a_line_that_is_no_entry_is_passed_over() {
        assert_eq!(
            handed(b"-- No entries --\n{\"a\":\"b\"}\n\n{\"c\":\"d\"}"),
            ["{\"a\":\"b\"}", "{\"c\":\"d\"}"]
        );
        assert_eq!(handed(b""), [""; 0]);
    }

    #[test]
    fn a_stream_ends_when_the_reader_breaks_off() {
        let mut seen = 0;
        let end = hand_on(&b"{}\n{}\n{}\n"[..], &mut |_| {
            seen += 1;
            ControlFlow::Break(())
        });
        assert!(matches!(end, Ok(ControlFlow::Break(()))));
        assert_eq!(seen, 1);
    }

    /// The fields of the one entry `out` holds, which has to be within the limit.
    fn one(out: &str) -> Map<String, Json> {
        let seen = handed(out.as_bytes());
        assert_eq!(seen.len(), 2, "the entry and the one behind it");
        assert_eq!(seen.last().unwrap(), "{}");
        let entry = seen.first().unwrap();
        assert!(entry.len() <= ENTRY_MAX, "{} bytes", entry.len());
        serde_json::from_str(entry).unwrap()
    }

    #[test]
    fn a_long_message_is_cut_and_the_fields_around_it_stay() {
        // Escapes and wide characters, so that a cut in the middle of one would show
        for part in ["x", "\\n", "\\u001b", "é", "\\\\", "\\\""] {
            let long = part.repeat(ENTRY_MAX);
            let entry = one(&format!("{{\"A\":\"1\",\"MESSAGE\":\"{long}\",\"B\":\"2\"}}\n{{}}\n"));
            assert_eq!(word(&entry, "A"), Some("1"));
            assert_eq!(word(&entry, "B"), Some("2"), "behind {part}");
            assert!(word(&entry, "MESSAGE").unwrap().ends_with('…'));
        }
    }

    #[test]
    fn a_long_message_of_bytes_is_cut_too() {
        let long = "255,".repeat(ENTRY_MAX);
        let entry = one(&format!("{{\"MESSAGE\":[{long}1],\"B\":\"2\"}}\n{{}}\n"));
        assert_eq!(word(&entry, "B"), Some("2"));
        assert!(text(entry.get("MESSAGE").unwrap()).unwrap().ends_with('…'));
    }

    #[test]
    fn an_entry_of_the_limits_length_is_whole() {
        let frame = "{\"M\":\"\"}\n".len();
        let entry = format!("{{\"M\":\"{}\"}}\n", "x".repeat(ENTRY_MAX - frame));
        assert_eq!(entry.len(), ENTRY_MAX);
        assert_eq!(handed(entry.as_bytes()), [entry.trim_end()]);
    }

    #[test]
    fn numbers_become_one_sign_each() {
        for (message, kind) in [
            ("", ""),
            ("took 12 ms", "took # ms"),
            ("took 1.25 ms.", "took # ms."),
            ("v1.2.3 of 10.0.0.1:80", "v# of #:#"),
            ("7", "#"),
            ("no. 5.", "no. #."),
        ] {
            assert_eq!(numbered(message), kind);
        }
    }

    #[test]
    fn a_child_is_ended_when_the_reader_breaks_off() {
        // It would run for ever: the test ends only when the child was ended
        let mut command = Command::new("yes");
        command.arg("{}");
        assert!(run(&mut command, &mut |_| ControlFlow::Break(())).is_ok());
    }

    #[test]
    fn a_program_that_is_not_there_is_an_error_with_its_cause() {
        let mut command = Command::new("no-such-program-of-logweaver");
        let error = run(&mut command, &mut |_| ControlFlow::Continue(())).unwrap_err();
        assert!(matches!(error, ExportError::Run(e) if e.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn a_run_holds_an_echo_up_to_its_end() {
        let run = |end, last| RunAt {
            id: eventfull_core::RunId {
                record: [1; 16],
                nonce: 0,
            },
            started: Utc(100),
            last,
            end,
            version: String::new(),
            pieces: Vec::new(),
            has_beginning: true,
        };
        let running = run(RunEnd::Running, Some(Utc(200)));
        assert!(holds(&running, Utc(100)) && holds(&running, Utc(i64::MAX)) && !holds(&running, Utc(99)));
        let killed = run(RunEnd::Killed, Some(Utc(200)));
        assert!(holds(&killed, Utc(200)), "its last record");
        assert!(!holds(&killed, Utc(201)), "what only the journal has");
        let finished = run(RunEnd::Finished, Some(Utc(200)));
        assert!(holds(&finished, Utc(200 + ECHO_LAG.get())) && !holds(&finished, Utc(201 + ECHO_LAG.get())));
        assert!(!holds(&run(RunEnd::Killed, None), Utc(101)), "a run without records");
    }
}
