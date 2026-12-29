//! The echo: records at or above a level written as text lines, one each, to stdout or another output.
//!
//! A service under systemd writes its stdout into the journal, so `journalctl` reads the records it echoes. The drain
//! thread formats the lines into a queue of [`Echo::queue_max`] bytes, and a thread of the echo's own writes them
//! out. A line that finds the queue full is lost and counted ([`logweaver_core::Loss::Echo`]): a slow output never
//! holds up the drain, and the logging threads never wait for either.

use std::fmt::{self, Write as _};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use crate::privacy::{Echoed, Privacies, SitePrivacy, TextRule, is_secret};
use crate::repeats::{Folded, Folding, Repeats};
use exact_units::{Bytes, Count, Millis, Nanos, units};
use logweaver_core::{FIELDS_MAX, Piece, pieces};
use logweaver_marks::{CALLSITES_MAX, Callsite, CallsiteId, Level, Mark, MarkKind, Records, Value};

/// Bytes of lines the echo queues for its output unless [`Echo::queue_max`] says otherwise.
pub const ECHO_QUEUE_MAX_DEFAULT: Bytes<u32> = Bytes::new(64 << 10);

/// How long the end of the writer waits for the echo to write out its queue unless [`Echo::end_wait`] says otherwise.
pub const ECHO_END_WAIT_DEFAULT: Millis<u64> = Millis::new(1000);

/// Where the echo writes, which records, and how: records at or above a level as text lines.
///
/// A line reads `INFO app::units: unit 7 overdue doing="pass 2"`: the level, the callsite's target, its message with
/// the fields put in, or its name when it has no message, then the fields the message does not name. A text value
/// with a space, a quote or an equals sign is quoted; a control character is escaped, so each record is one line.
///
/// An output such as a journal is read by more people than the run, so the echo hides what the run keeps:
///
/// | Field | The echo writes |
/// |---|---|
/// | `plain`, or an unmarked number or bool | the value |
/// | `private`, or unmarked text or bytes | its [`Shape`](logweaver_core::Shape): `<text, 6 bytes>` |
/// | `secret` | `<secret>` |
///
/// The formatted message of a `tracing` or `log` record is unmarked text, so its line shows `<text, 40 bytes>` in its
/// place. [`Self::show_unmarked`] shows such values, for a program whose output nobody else reads; the rule
/// `message` = plain ([`PrivacyRules`](crate::PrivacyRules)) shows the messages alone.
///
/// The echo sees only the records the filter selects: its level narrows them further.
///
/// ```
/// use logweaver::Echo;
/// use logweaver_marks::Level;
///
/// let echo = Echo::stdout(Level::Info).priority(true);
/// # let _ = echo;
/// ```
pub struct Echo {
    level: Level,
    spans: bool,
    priority: bool,
    show_unmarked: bool,
    queue_max: Bytes<u32>,
    end_wait: Millis<u64>,
    repeats: Option<Repeats>,
    out: Box<dyn Write + Send>,
}

impl fmt::Debug for Echo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Echo")
            .field("level", &self.level)
            .field("spans", &self.spans)
            .field("priority", &self.priority)
            .field("show_unmarked", &self.show_unmarked)
            .field("queue_max", &self.queue_max)
            .field("end_wait", &self.end_wait)
            .field("repeats", &self.repeats)
            .finish_non_exhaustive()
    }
}

impl Echo {
    /// An echo of the records at `level` and above to the process's stdout.
    pub fn stdout(level: Level) -> Self {
        Self::to(level, std::io::stdout())
    }

    /// An echo of the records at `level` and above to `out`.
    pub fn to(level: Level, out: impl Write + Send + 'static) -> Self {
        Self {
            level,
            spans: false,
            priority: false,
            show_unmarked: false,
            queue_max: ECHO_QUEUE_MAX_DEFAULT,
            end_wait: ECHO_END_WAIT_DEFAULT,
            repeats: None,
            out: Box::new(out),
        }
    }

    /// Echoes spans too, each at its end with its duration: `elapsed=1.250ms`.
    ///
    /// Off by default: spans are at info unless they name a level, and a line per step would crowd a journal.
    pub fn spans(mut self, on: bool) -> Self {
        self.spans = on;
        self
    }

    /// Starts each line with its level's syslog priority, `<3>` for an error to `<7>` for debug and trace.
    ///
    /// journald reads the prefix from a service's stdout and keeps the line at that priority, so `journalctl -p warning`
    /// selects by level.
    pub fn priority(mut self, on: bool) -> Self {
        self.priority = on;
        self
    }

    /// Writes the values of unmarked fields as they are, the messages of `tracing` and `log` among them.
    ///
    /// Off by default: a field nobody marked may hold a name or a path, and a journal has readers the run has not. A
    /// private value is written as its shape and a secret one as `<secret>` either way.
    pub fn show_unmarked(mut self, on: bool) -> Self {
        self.show_unmarked = on;
        self
    }

    /// Queues at most `max` bytes of lines for the output; a line past it is lost and counted.
    ///
    /// The echo holds two buffers of this size: the queue, and the lines being written.
    pub fn queue_max(mut self, max: Bytes<u32>) -> Self {
        self.queue_max = max;
        self
    }

    /// Writes the first lines of a callsite in each period and counts the rest, as `repeats` says; without it every line
    /// is written.
    ///
    /// The count follows as a line of its own at the period's end: `WARN app::disk: disk slow repeated=117`. It names
    /// the callsite and holds no value of the lines counted: a field in the message stands as `{name}`. The writer's end
    /// writes the counts left.
    ///
    /// An error's line is thinned like any other. The run keeps every record.
    pub fn repeats(mut self, repeats: Repeats) -> Self {
        self.repeats = Some(repeats);
        self
    }

    /// Waits at most `wait` at the end of the writer for the output to take the lines queued; those it did not take
    /// are counted lost.
    pub fn end_wait(mut self, wait: Millis<u64>) -> Self {
        self.end_wait = wait;
        self
    }
}

/// The lines queued for the output.
struct Queue {
    text: Vec<u8>,
    lines: u64,
    max: usize,
    /// The writer ended: the echo's thread writes what is queued and stops.
    end: bool,
}

impl Queue {
    /// Whether `line` was queued: not once the writer ended, nor when it does not fit.
    fn push(&mut self, line: &str) -> bool {
        if self.end || self.text.len().saturating_add(line.len()) > self.max {
            return false;
        }
        self.text.extend_from_slice(line.as_bytes());
        self.lines = self.lines.saturating_add(1);
        true
    }
}

/// What the drain's side and the echo's thread share.
struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    lost: AtomicU64,
}

impl Shared {
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lose(&self, lines: u64) {
        self.lost.fetch_add(lines, Ordering::Relaxed);
    }
}

/// How the lines are written.
#[derive(Clone, Copy, Debug)]
struct Style {
    level: Level,
    spans: bool,
    priority: bool,
    show_unmarked: bool,
}

/// An echo running: the drain's side, which formats and queues, and the thread that writes the queue out.
pub(crate) struct Echoing {
    style: Style,
    end_wait: Millis<u64>,
    shared: Arc<Shared>,
    done: Receiver<()>,
    thread: Option<JoinHandle<()>>,
    /// The callsites seen, at their id less one.
    callsites: Vec<Option<&'static Callsite>>,
    line: String,
    folding: Option<Folding>,
}

impl fmt::Debug for Echoing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Echoing")
            .field("style", &self.style)
            .field("lost", &self.lost())
            .finish_non_exhaustive()
    }
}

impl Echoing {
    /// Starts the thread named `logweaver echo` that writes the lines into `echo`'s output.
    pub(crate) fn start(echo: Echo) -> std::io::Result<Self> {
        let max = usize::try_from(echo.queue_max.get()).unwrap_or(usize::MAX);
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                text: Vec::with_capacity(max),
                lines: 0,
                max,
                end: false,
            }),
            ready: Condvar::new(),
            lost: AtomicU64::new(0),
        });
        let (finished, done) = mpsc::sync_channel(1);
        let theirs = Arc::clone(&shared);
        let out = echo.out;
        let thread = std::thread::Builder::new()
            .name("logweaver echo".to_owned())
            .spawn(move || write_out(&theirs, out, &finished))?;
        Ok(Self {
            style: Style {
                level: echo.level,
                spans: echo.spans,
                priority: echo.priority,
                show_unmarked: echo.show_unmarked,
            },
            end_wait: echo.end_wait,
            shared,
            done,
            thread: Some(thread),
            callsites: Vec::new(),
            line: String::new(),
            folding: echo.repeats.map(Folding::new),
        })
    }

    /// Lines lost since the start: past the queue, refused by the output, or still queued at the end.
    pub(crate) fn lost(&self) -> Count<units::Line, u64> {
        Count::new(self.shared.lost.load(Ordering::Relaxed))
    }

    /// Keeps `callsite` for the records of `id`.
    pub(crate) fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) {
        let Some(index) = slot(id) else {
            return;
        };
        if self.callsites.len() <= index {
            self.callsites.resize(index.saturating_add(1), None);
        }
        if let Some(seen) = self.callsites.get_mut(index) {
            *seen = Some(callsite);
        }
    }

    /// The callsite of `id`: kept, else looked up and kept.
    fn find(&mut self, id: CallsiteId) -> Option<&'static Callsite> {
        let known = slot(id).and_then(|index| self.callsites.get(index).copied().flatten());
        if known.is_some() {
            return known;
        }
        let callsite = logweaver_marks::callsite(id)?;
        self.callsite(id, callsite);
        Some(callsite)
    }

    /// Queues a line for each of `records` that the echo selects; a line past the queue is counted lost.
    ///
    /// `privacy` says which values a line shows; the record of a callsite it does not know is counted lost.
    pub(crate) fn records(&mut self, records: Records<'_>, privacy: &mut Privacies) {
        let shared = Arc::clone(&self.shared);
        let texts = privacy.texts();
        let mut queue = None;
        let (mut queued, mut lost) = (0_u64, 0_u64);
        for mark in records {
            let Some(callsite) = self.find(mark.callsite) else {
                continue;
            };
            if !self.style.selects(callsite) {
                continue;
            }
            if let Some(folding) = &mut self.folding
                && !folding.writes(mark.callsite, mark.end)
            {
                continue;
            }
            self.line.clear();
            let written = privacy.of(mark.callsite).is_some_and(|privacy| {
                format_line(&mut self.line, (callsite, privacy, texts.as_ref()), &mark, self.style).is_ok()
            });
            if !written {
                lost = lost.saturating_add(1);
                continue;
            }
            let queue = queue.get_or_insert_with(|| shared.queue());
            if queue.push(&self.line) {
                queued = queued.saturating_add(1);
            } else {
                lost = lost.saturating_add(1);
            }
        }
        drop(queue);
        if queued > 0 {
            shared.ready.notify_one();
        }
        if lost > 0 {
            shared.lose(lost);
        }
    }

    /// Queues the counts of the periods that ended by `now`; every count when it is `None`.
    pub(crate) fn repeated(&mut self, now: Option<Nanos<u64>>) {
        let Some(folding) = &mut self.folding else {
            return;
        };
        for folded in folding.due(now) {
            self.count_line(folded);
        }
    }

    /// Queues the line that says how many lines of a callsite were not written; past the queue it is counted lost.
    fn count_line(&mut self, folded: Folded) {
        let Some(callsite) = self.find(folded.callsite) else {
            return;
        };
        self.line.clear();
        let written = format_count(&mut self.line, callsite, folded.lines, self.style.priority);
        if written.is_ok() && self.shared.queue().push(&self.line) {
            self.shared.ready.notify_one();
        } else {
            self.shared.lose(1);
        }
    }

    /// Ends the echo: waits at most [`Echo::end_wait`] for its thread to write the queue out, and counts lost what it
    /// did not take. Lines the output is taking then may still be written.
    pub(crate) fn end(&mut self) {
        self.repeated(None);
        self.shared.queue().end = true;
        self.shared.ready.notify_one();
        let wait = Duration::from_millis(self.end_wait.get());
        match self.done.recv_timeout(wait) {
            Ok(()) | Err(RecvTimeoutError::Disconnected) => {
                if let Some(thread) = self.thread.take() {
                    // A panic of the output loses the lines queued, which are counted below
                    let _ended = thread.join();
                }
            }
            // The output holds the thread: it is let go, and ends once the output returns
            Err(RecvTimeoutError::Timeout) => self.thread = None,
        }
        let mut queue = self.shared.queue();
        let left = std::mem::take(&mut queue.lines);
        queue.text.clear();
        drop(queue);
        self.shared.lose(left);
    }
}

impl Drop for Echoing {
    fn drop(&mut self) {
        self.repeated(None);
        // Ended without `end`: the thread writes what is queued and stops, unwaited
        self.shared.queue().end = true;
        self.shared.ready.notify_one();
    }
}

impl Style {
    /// Whether the echo writes the records of `callsite`.
    fn selects(self, callsite: &Callsite) -> bool {
        // Error is the least of the levels: "at or above" is "at most" in their order
        callsite.level() <= self.level && (self.spans || callsite.kind() == MarkKind::Instant)
    }
}

/// The index of `id` among the callsites kept; `None` past [`CALLSITES_MAX`].
pub(crate) fn slot(id: CallsiteId) -> Option<usize> {
    let index = usize::try_from(id.get()).ok()?.checked_sub(1)?;
    (index < CALLSITES_MAX).then_some(index)
}

/// The echo's thread: writes the queue out whenever it holds lines, until the writer ends and the queue is empty.
fn write_out(shared: &Shared, mut out: Box<dyn Write + Send>, finished: &SyncSender<()>) {
    let mut taken = Vec::new();
    loop {
        let lines = {
            let mut queue = shared.queue();
            while queue.text.is_empty() && !queue.end {
                queue = shared.ready.wait(queue).unwrap_or_else(PoisonError::into_inner);
            }
            if queue.text.is_empty() {
                break;
            }
            std::mem::swap(&mut queue.text, &mut taken);
            std::mem::take(&mut queue.lines)
        };
        if out.write_all(&taken).and_then(|()| out.flush()).is_err() {
            shared.lose(lines);
        }
        taken.clear();
    }
    // The end does not wait when its wait ran out
    let _told = finished.try_send(());
}

/// Writes the line of `mark`, of `callsite`, into `line` in `style`, each value as `privacy` lets it show and each text
/// as `texts` has it.
fn format_line(
    line: &mut String,
    (callsite, privacy, texts): (&Callsite, &SitePrivacy, Option<&TextRule>),
    mark: &Mark<'_>,
    style: Style,
) -> fmt::Result {
    head(line, callsite, style.priority)?;
    let rewritten: [Option<String>; FIELDS_MAX] = match texts {
        Some(rule) => {
            let mut rewritten = [const { None }; FIELDS_MAX];
            for arg in mark.args.clone() {
                if let Some(slot) = rewritten.get_mut(usize::from(arg.field)) {
                    *slot = rule.rewritten(arg.value);
                }
            }
            rewritten
        }
        None => [const { None }; FIELDS_MAX],
    };
    let mut values: [Option<Echoed<'_>>; FIELDS_MAX] = [None; FIELDS_MAX];
    for (index, value) in values.iter_mut().enumerate() {
        // Named whether or not the record holds a value: the macros leave it out
        *value = is_secret(privacy.field(index)).then_some(Echoed::Secret);
    }
    for arg in mark.args.clone() {
        let index = usize::from(arg.field);
        if let Some(value) = values.get_mut(index) {
            let shown = match rewritten.get(index) {
                Some(Some(text)) => Value::Str(text),
                _ => arg.value,
            };
            *value = Some(Echoed::of(privacy.field(index), shown, style.show_unmarked));
        }
    }
    let placed = message(line, callsite, &values)?;
    for (i, field) in callsite.fields().iter().enumerate() {
        let Some(&Some(value)) = values.get(i) else {
            continue;
        };
        if placed.get(i) == Some(&false) {
            write!(line, " {}=", field.name)?;
            quoted(line, value)?;
        }
    }
    if callsite.kind() == MarkKind::Span {
        let ns = mark.end.get().saturating_sub(mark.start.get());
        let (ms, rest) = (
            ns.checked_div(1_000_000).unwrap_or(0),
            ns.checked_rem(1_000_000).unwrap_or(0),
        );
        write!(line, " elapsed={ms}.{:03}ms", rest.checked_div(1000).unwrap_or(0))?;
    }
    if mark.args_lost {
        line.push_str(" args_lost=true");
    }
    line.push('\n');
    Ok(())
}

/// Writes the line that says `lines` lines of `callsite` were not written: its message without values, then the count.
fn format_count(line: &mut String, callsite: &Callsite, lines: Count<units::Line, u64>, priority: bool) -> fmt::Result {
    head(line, callsite, priority)?;
    message(line, callsite, &[None; FIELDS_MAX])?;
    writeln!(line, " repeated={}", lines.get())
}

/// Writes how a line of `callsite` begins: its level's syslog priority when `priority`, its level and its target.
fn head(line: &mut String, callsite: &Callsite, priority: bool) -> fmt::Result {
    let level = callsite.level();
    if priority {
        write!(line, "<{}>", syslog_priority(level))?;
    }
    write!(line, "{} {}: ", level.as_str(), callsite.target())
}

/// Writes the message of `callsite` with `values` put in, or its name when it has none: which fields it put in.
fn message(
    line: &mut String,
    callsite: &Callsite,
    values: &[Option<Echoed<'_>>; FIELDS_MAX],
) -> Result<[bool; FIELDS_MAX], fmt::Error> {
    let mut placed = [false; FIELDS_MAX];
    if callsite.message().is_empty() {
        escaped(line, callsite.name())?;
    }
    for piece in pieces(callsite.message()) {
        let name = match piece {
            Piece::Text(text) => {
                escaped(line, text)?;
                continue;
            }
            Piece::Field(name) => name,
        };
        let index = callsite.fields().iter().position(|field| field.name == name);
        if let Some((i, value)) = index.and_then(|i| Some((i, values.get(i).copied().flatten()?))) {
            plain(line, value)?;
            if let Some(done) = placed.get_mut(i) {
                *done = true;
            }
        } else {
            line.push('{');
            escaped(line, name)?;
            line.push('}');
        }
    }
    Ok(placed)
}

/// The syslog priority of `level`: 3 (err) for an error, 4 (warning), 6 (info), and 7 (debug) for debug and trace.
const fn syslog_priority(level: Level) -> u8 {
    match level {
        Level::Error => 3,
        Level::Warn => 4,
        Level::Info => 6,
        Level::Debug | Level::Trace => 7,
    }
}

/// Writes `text` with its control characters escaped, so it stays on its line.
fn escaped(line: &mut String, text: &str) -> fmt::Result {
    for c in text.chars() {
        if c.is_control() {
            write!(line, "{}", c.escape_default())?;
        } else {
            line.push(c);
        }
    }
    Ok(())
}

/// Writes `value` as the message puts it in: text as it is, its control characters escaped.
fn plain(line: &mut String, value: Echoed<'_>) -> fmt::Result {
    match value {
        Echoed::Value(Value::Str(text)) => escaped(line, text),
        other => quoted(line, other),
    }
}

/// Writes `value` as a field's value after its name: text quoted when it holds a space, a quote, an equals sign or a
/// control character, or is empty; bytes in hex; a shape or `<secret>` as it is.
fn quoted(line: &mut String, value: Echoed<'_>) -> fmt::Result {
    let value = match value {
        Echoed::Value(value) => value,
        hidden @ (Echoed::Shape(_) | Echoed::Secret) => return write!(line, "{hidden}"),
    };
    match value {
        Value::U64(n) => write!(line, "{n}"),
        Value::I64(n) => write!(line, "{n}"),
        Value::F64(x) => write!(line, "{x}"),
        Value::Bool(b) => write!(line, "{b}"),
        Value::Str(text) => {
            let bare = !text.is_empty()
                && !text
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || c == '"' || c == '=');
            if bare {
                line.push_str(text);
                Ok(())
            } else {
                write!(line, "{text:?}")
            }
        }
        Value::Bytes(bytes) => {
            line.push_str("0x");
            bytes.iter().try_for_each(|b| write!(line, "{b:02x}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Secs;
    use logweaver_marks::{Drain, Filter, Sink, ThreadInfo, info, set_filter};
    use logweaver_testkit::out::Out;

    use super::*;

    /// An echo as the sink of a drain, its counts asked for by the test.
    struct Alone(Echoing, Privacies);

    impl Sink for Alone {
        fn callsite(&mut self, id: CallsiteId, callsite: &'static Callsite) {
            self.0.callsite(id, callsite);
        }

        fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
            self.0.records(records, &mut self.1);
        }

        fn gauge(&mut self, _at: Nanos<u64>, _name: &'static str, _value: i64) {}
    }

    /// An echo into `out` that writes a callsite's first line, then a count a century.
    fn thinned(out: Out) -> Alone {
        set_filter(Filter::up_to(Level::Info));
        let repeats = Repeats {
            first: Count::new(1),
            every: Secs::new(u32::MAX),
        };
        let echo = Echoing::start(Echo::to(Level::Info, out).repeats(repeats)).unwrap();
        Alone(echo, Privacies::default())
    }

    #[test]
    fn a_count_that_comes_due_is_written_without_a_new_record() {
        let (out, gate) = Out::open();
        let mut echo = thinned(out);
        for _ in 0..3 {
            info!("polled");
        }
        Drain::new().drain(&mut echo);
        echo.0.repeated(Some(Nanos::new(u64::MAX)));
        gate.wait_lines(Count::new(2));
        let target = module_path!();
        assert_eq!(
            gate.text(),
            format!("INFO {target}: polled\nINFO {target}: polled repeated=2\n")
        );
    }

    #[test]
    fn an_echo_dropped_without_its_end_still_writes_the_counts() {
        let (out, gate) = Out::open();
        let mut echo = thinned(out);
        for _ in 0..3 {
            info!("polled");
        }
        Drain::new().drain(&mut echo);
        drop(echo);
        gate.wait_lines(Count::new(2));
        assert!(gate.text().ends_with(": polled repeated=2\n"), "{}", gate.text());
    }
}
