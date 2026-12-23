//! A trace as Chrome's trace event JSON (QRY-6): opened by Perfetto's trace processor and `chrome://tracing`.
//!
//! One Chrome process (`pid`) per run the trace was read from, one thread (`tid`) per lane: a thread's own lane, or a
//! pseudo-thread per async span lane. A span becomes a complete event (`"X"`), an instant a point event (`"i"`). A
//! node that continues the trace from another process or thread ([`Joined::Continued`]), or that another thread
//! caused ([`Joined::Caused`]), also gets a flow event pair to its parent, so Perfetto draws the link; a node
//! [`Joined::Nested`] in its parent needs none, since Chrome nests same-thread events by their times alone.
//!
//! A policy decides what the file shows of private values, in the fields and in the messages put together from them.
//! A secret one is hidden under every policy.
//!
//! [`write()`] stops at `cap` nodes; [`Written::truncated`] says whether some of the trace was left out.

use std::collections::BTreeSet;
use std::io::{self, Write};

use eventfull_store::PieceSources;
use exact_units::{Count, units};
use logweaver_core::Value;
use logweaver_redact::{Policy, Redacted};

use crate::join::{Mark, Runs};
use crate::sites;
use crate::trace::{Joined, Node, Trace};

/// Chrome trace event nodes [`write()`] writes at most, a default a caller may lower or raise.
pub const EVENTS_MAX: Count<units::Item, u32> = Count::new(1 << 18);

/// The low bound of the pseudo-thread ids [`write()`] gives async span lanes, apart from any real thread id.
const ASYNC_TID_BASE: u64 = 1 << 32;

/// What [`write()`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// Nodes of the trace written as a complete or an instant event.
    pub nodes: usize,
    /// JSON event objects written in all: [`Self::nodes`], their flow events, and the process and thread names.
    pub events: usize,
    /// Whether `cap` left nodes of the trace out.
    pub truncated: bool,
}

/// Writes `trace`'s nodes, read from `runs`, as Chrome trace event JSON (a bare array of events) to `out`, at most
/// `cap` of them.
///
/// `policy` replaces the private values: [`Policy::Shape`] for a file that others may read, [`Policy::Keep`] only for
/// a reader who may see them.
///
/// # Errors
///
/// When `out` fails to write.
pub fn write<P: PieceSources>(
    trace: &Trace,
    runs: &Runs<P>,
    policy: &Policy,
    cap: Count<units::Item, u32>,
    out: &mut impl Write,
) -> io::Result<Written> {
    let cap = usize::try_from(cap.get()).unwrap_or(usize::MAX);
    let mut written = Written::default();
    let mut pids: BTreeSet<usize> = BTreeSet::new();
    let mut tids: BTreeSet<(usize, u64)> = BTreeSet::new();
    let mut flow_id: u64 = 0;
    let mut first = true;

    out.write_all(b"[")?;
    for node in &trace.nodes {
        if written.nodes >= cap {
            written.truncated = true;
            break;
        }
        let pid = node.mark.run;
        let tid = tid_of(&node.mark);
        if pids.insert(pid) {
            write_metadata(out, &mut first, pid, 0, "process_name", &process_name(runs, pid))?;
            written.events = written.events.saturating_add(1);
        }
        if tids.insert((pid, tid)) {
            write_metadata(out, &mut first, pid, tid, "thread_name", &thread_name(runs, &node.mark))?;
            written.events = written.events.saturating_add(1);
        }
        write_node(out, &mut first, (pid, tid), node, policy)?;
        written.nodes = written.nodes.saturating_add(1);
        written.events = written.events.saturating_add(1);

        let label = match node.joined {
            Joined::Continued => Some("continues"),
            Joined::Caused => Some("caused"),
            Joined::Root { .. } | Joined::Nested => None,
        };
        if let Some(label) = label
            && let Some(parent) = node.parent.and_then(|p| trace.node(p))
        {
            flow_id = flow_id.saturating_add(1);
            write_flow(out, &mut first, parent, node, flow_id, label)?;
            written.events = written.events.saturating_add(2);
        }
    }
    out.write_all(b"]")?;
    Ok(written)
}

/// The Chrome `tid` of `mark`: its real thread id, or a pseudo-thread past [`ASYNC_TID_BASE`] for an async span lane.
fn tid_of(mark: &Mark) -> u64 {
    if mark.asynchronous {
        u64::from(mark.depth).saturating_add(ASYNC_TID_BASE)
    } else {
        u64::from(mark.id.thread.get())
    }
}

/// The name of run `run`'s process: what it told eventfull it was, else its run number.
fn process_name<P: PieceSources>(runs: &Runs<P>, run: usize) -> String {
    runs.runs
        .get(run)
        .and_then(|r| r.chain.described().producer.clone())
        .unwrap_or_else(|| format!("run {run}"))
}

/// The name of `mark`'s thread: its lane's name, `"async N"` for an async span lane, else its thread number.
fn thread_name<P: PieceSources>(runs: &Runs<P>, mark: &Mark) -> String {
    let fallback = || format!("thread {}", mark.id.thread.get());
    let Some(run) = runs.runs.get(mark.run) else {
        return fallback();
    };
    let Some(lane) = run.lanes.iter().find(|l| l.track == mark.track) else {
        return fallback();
    };
    if lane.asynchronous {
        return format!("async {}", lane.depth);
    }
    crate::scan::thread_of(run, lane, mark)
}

/// A `"M"` metadata event naming `pid` or `tid`'s `name` as `value`.
fn write_metadata(
    out: &mut impl Write,
    first: &mut bool,
    pid: usize,
    tid: u64,
    name: &str,
    value: &str,
) -> io::Result<()> {
    comma(out, first)?;
    write!(out, "{{\"ph\":\"M\",\"pid\":{pid},\"tid\":{tid},\"name\":")?;
    write_json_string(out, name)?;
    out.write_all(b",\"args\":{\"name\":")?;
    write_json_string(out, value)?;
    out.write_all(b"}}")
}

/// `node`'s event on process and thread `(pid, tid)`: a complete event (`"X"`) for a span, an instant (`"i"`) for a
/// mark.
fn write_node(
    out: &mut impl Write,
    first: &mut bool,
    (pid, tid): (usize, u64),
    node: &Node,
    policy: &Policy,
) -> io::Result<()> {
    comma(out, first)?;
    let instant = node.is_instant();
    out.write_all(if instant {
        b"{\"ph\":\"i\",\"s\":\"t\","
    } else {
        b"{\"ph\":\"X\","
    })?;
    write!(out, "\"pid\":{pid},\"tid\":{tid},\"ts\":")?;
    write_micros(out, node.start.0)?;
    if !instant {
        out.write_all(b",\"dur\":")?;
        write_micros_u64(out, node.total.get())?;
    }
    out.write_all(b",\"name\":")?;
    write_json_string(out, node.name().unwrap_or("?"))?;
    if let Some(site) = &node.site {
        out.write_all(b",\"cat\":")?;
        write_json_string(out, site.level.as_str())?;
    }
    write_args(out, node, policy)?;
    out.write_all(b"}")
}

/// `node`'s `"args"`: its message and its callsite's fields as `policy` lets them through, the time it ran itself, its
/// clock error, and the span it continues when none of the runs holds it.
fn write_args(out: &mut impl Write, node: &Node, policy: &Policy) -> io::Result<()> {
    out.write_all(b",\"args\":{")?;
    let mut first = true;
    if let Some(site) = &node.site {
        let seen = sites::redact(site, &node.mark.item.args, policy);
        if !seen.message.is_empty() {
            comma(out, &mut first)?;
            out.write_all(b"\"message\":")?;
            write_json_string(out, &seen.message)?;
        }
        for (name, value) in seen.fields {
            comma(out, &mut first)?;
            write_json_string(out, name)?;
            out.write_all(b":")?;
            match value {
                Redacted::Kept(value) => write_value(out, value)?,
                hidden => write_json_string(out, &hidden.to_string())?,
            }
        }
    }
    if node.mark.item.args_lost {
        comma(out, &mut first)?;
        out.write_all(b"\"argsLost\":true")?;
    }
    if !node.is_instant() {
        comma(out, &mut first)?;
        write!(out, "\"selfNs\":{}", node.self_time.get())?;
    }
    if node.error.get() > 0 {
        comma(out, &mut first)?;
        write!(out, "\"alignErrorNs\":{}", node.error.get())?;
    }
    if let Joined::Root {
        remote_parent: Some(span),
    } = node.joined
    {
        comma(out, &mut first)?;
        out.write_all(b"\"remoteParentSpan\":\"")?;
        for b in span.0 {
            write!(out, "{b:02x}")?;
        }
        out.write_all(b"\"")?;
    }
    out.write_all(b"}")
}

/// An argument's value as a JSON value: text and bytes quoted, a non-finite float as `null`.
fn write_value(out: &mut impl Write, value: Value<'_>) -> io::Result<()> {
    match value {
        Value::U64(n) => write!(out, "{n}"),
        Value::I64(n) => write!(out, "{n}"),
        Value::F64(x) if x.is_finite() => write!(out, "{x}"),
        Value::F64(_) => out.write_all(b"null"),
        Value::Bool(b) => write!(out, "{b}"),
        Value::Str(s) => write_json_string(out, s),
        Value::Bytes(bytes) => {
            out.write_all(b"\"0x")?;
            for b in bytes {
                write!(out, "{b:02x}")?;
            }
            out.write_all(b"\"")
        }
    }
}

/// A flow event pair from `parent` to `child`, sharing `id`: `"s"` on the parent, `"f"` with a binding point on the
/// child, so Perfetto draws the link `label` names.
fn write_flow(
    out: &mut impl Write,
    first: &mut bool,
    parent: &Node,
    child: &Node,
    id: u64,
    label: &str,
) -> io::Result<()> {
    comma(out, first)?;
    write!(
        out,
        "{{\"ph\":\"s\",\"cat\":\"flow\",\"id\":{id},\"pid\":{},\"tid\":{},\"ts\":",
        parent.mark.run,
        tid_of(&parent.mark),
    )?;
    write_micros(out, parent.start.0)?;
    out.write_all(b",\"name\":")?;
    write_json_string(out, label)?;
    out.write_all(b"}")?;

    comma(out, first)?;
    write!(
        out,
        "{{\"ph\":\"f\",\"bp\":\"e\",\"cat\":\"flow\",\"id\":{id},\"pid\":{},\"tid\":{},\"ts\":",
        child.mark.run,
        tid_of(&child.mark),
    )?;
    write_micros(out, child.start.0)?;
    out.write_all(b",\"name\":")?;
    write_json_string(out, label)?;
    out.write_all(b"}")
}

/// A `,` before every value but the first.
fn comma(out: &mut impl Write, first: &mut bool) -> io::Result<()> {
    if *first {
        *first = false;
        Ok(())
    } else {
        out.write_all(b",")
    }
}

/// `ns` nanoseconds as a JSON number of microseconds, exactly: integer division and remainder, never a float cast.
fn write_micros(out: &mut impl Write, ns: i64) -> io::Result<()> {
    if ns < 0 {
        out.write_all(b"-")?;
    }
    write_micros_u64(out, ns.unsigned_abs())
}

/// As [`write_micros`], for a magnitude already known not to be negative.
fn write_micros_u64(out: &mut impl Write, ns: u64) -> io::Result<()> {
    write!(out, "{}.{:03}", ns / 1000, ns % 1000)
}

/// A JSON string literal of `s`, with its control characters escaped.
fn write_json_string(out: &mut impl Write, s: &str) -> io::Result<()> {
    out.write_all(b"\"")?;
    for c in s.chars() {
        match c {
            '"' => out.write_all(b"\\\"")?,
            '\\' => out.write_all(b"\\\\")?,
            '\n' => out.write_all(b"\\n")?,
            '\r' => out.write_all(b"\\r")?,
            '\t' => out.write_all(b"\\t")?,
            c if u32::from(c) < 0x20 => write!(out, "\\u{:04x}", u32::from(c))?,
            c => write!(out, "{c}")?,
        }
    }
    out.write_all(b"\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(f: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        f(&mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_string_escapes_its_control_characters() {
        assert_eq!(
            text(|out| write_json_string(out, "a\"b\\c\nd\te\u{1}")),
            "\"a\\\"b\\\\c\\nd\\te\\u0001\""
        );
    }

    #[test]
    fn micros_are_exact_on_both_sides_of_zero() {
        assert_eq!(text(|out| write_micros(out, 1_234_567)), "1234.567");
        assert_eq!(text(|out| write_micros(out, -1_234_567)), "-1234.567");
        assert_eq!(text(|out| write_micros(out, 0)), "0.000");
    }

    #[test]
    fn an_async_lane_s_tid_never_collides_with_a_thread_s() {
        let thread = Mark {
            run: 0,
            track: eventfull_core::TrackId(1),
            ordinal: 0,
            span: logweaver_core::SpanId([0; 8]),
            id: logweaver_core::MarkId {
                thread: logweaver_core::ThreadId::new(7).unwrap(),
                seq: exact_units::Seq::new(0),
            },
            depth: 7,
            asynchronous: false,
            clock: eventfull_time::ClockKey(0),
            start: eventfull_time::Tick(0),
            end: eventfull_time::Tick(0),
            item: logweaver_core::MarkItemOwned {
                callsite: logweaver_core::CallsiteId::new(1).unwrap(),
                seq: exact_units::Seq::new(0),
                cause: None,
                args_lost: false,
                args: Vec::new(),
                trace: None,
            },
        };
        let async_lane = Mark {
            asynchronous: true,
            ..thread.clone()
        };
        assert_ne!(
            tid_of(&thread),
            tid_of(&async_lane),
            "depth 7 is both a thread id and an async lane"
        );
    }
}
