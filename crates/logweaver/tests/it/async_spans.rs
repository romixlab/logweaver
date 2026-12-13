//! What a reader sees of async spans: lanes of their own, how each came to its end, and those still open.

use logweaver::{Settings, Writer, tracks};
use logweaver_core::{AsyncEnd, AsyncMarkItemOwned, OpenSpanItemOwned};
use logweaver_marks::{Drain, Filter, Level, async_span, end_span, set_filter, span};
use shrink_wrap::prelude::*;

use crate::common::{Read, dimension, finish, memory_writer, named};

/// An async span as read: its lane, its start and end, and its item.
type Spans = Vec<(u16, (i64, i64), AsyncMarkItemOwned)>;

fn async_spans(read: &Read) -> Spans {
    let mut spans = Vec::new();
    for (id, def) in read.tracks() {
        if dimension(&def, tracks::THREAD).as_deref() != Some(tracks::ASYNC) {
            continue;
        }
        let lane = dimension(&def, tracks::DEPTH).unwrap().parse().unwrap();
        for item in read.items(id) {
            let mark = AsyncMarkItemOwned::from_ww_bytes_owned(&item.payload).unwrap();
            spans.push((lane, (item.start, item.end), mark));
        }
    }
    spans
}

fn started(settings: Settings) -> (Writer, Drain) {
    set_filter(Filter::up_to(Level::Trace));
    (memory_writer(settings), Drain::new())
}

/// The lane of each span of `spans`, by its number on its thread, from 1.
fn lanes_by_seq(spans: &Spans) -> Vec<(u64, u16)> {
    let mut lanes: Vec<(u64, u16)> = spans.iter().map(|(lane, _, m)| (m.mark.seq.get(), *lane)).collect();
    lanes.sort_unstable();
    lanes
}

#[test]
fn async_spans_lie_on_lanes_of_their_own() {
    let (mut writer, mut drain) = started(Settings::default());
    let work = span!("work");
    let long = async_span!("call", n: u64 = 0, outcome: str = _);
    let short = async_span!("call", n: u64 = 1, outcome: str = _);
    end_span!(short, outcome = "refused");
    drain.drain(&mut writer);
    let later = async_span!("call", n: u64 = 2, outcome: str = _);
    end_span!(later, outcome = "approved");
    drop(long);
    drop(work);
    drain.drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());

    let read = finish(writer);
    let spans = async_spans(&read);
    assert_eq!(
        lanes_by_seq(&spans),
        [(2, 1), (3, 0), (4, 0)],
        "those that follow each other share a lane, the one over both has its own"
    );
    let ends: Vec<(u64, AsyncEnd)> = spans.iter().map(|(_, _, m)| (m.mark.seq.get(), m.end)).collect();
    assert!(ends.contains(&(2, AsyncEnd::Dropped)), "dropped without an end");
    assert!(ends.contains(&(3, AsyncEnd::Ended)), "ended");
    let defs = read.callsites();
    let callsites: Vec<_> = defs.iter().filter(|d| d.name == "call").map(|d| d.id).collect();
    assert!(
        spans.iter().all(|(_, _, m)| callsites.contains(&m.mark.callsite)),
        "each names its callsite"
    );
    let threads = read.lanes();
    assert_eq!(threads.len(), 1, "the thread has one lane: {threads:?}");
    let work = threads.first().unwrap();
    assert_eq!(work.depth, 0, "the async spans nest nothing under them");
    assert_eq!(
        work.items.first().unwrap().2.callsite,
        named(&defs, "work").id,
        "its lane holds its own span alone"
    );
}

/// The limit on depths holds for the async lanes too: no span is lost to it.
#[test]
fn past_the_most_lanes_the_last_takes_spans_that_overlap() {
    let (mut writer, mut drain) = started(Settings {
        depth_max: 2,
        ..Settings::default()
    });
    let calls: Vec<_> = (0..4).map(|_| async_span!("call", outcome: str = _)).collect();
    for call in calls {
        end_span!(call, outcome = "done");
    }
    drain.drain(&mut writer);
    assert_eq!(writer.lost().get(), 0, "none lost: {:?}", writer.failure());
    let spans = async_spans(&finish(writer));
    assert_eq!(
        lanes_by_seq(&spans),
        [(1, 0), (2, 1), (3, 1), (4, 1)],
        "the second lane takes what the first has no room for"
    );
}

#[test]
fn a_span_open_at_the_finish_is_written_as_open() {
    let (mut writer, mut drain) = started(Settings::default());
    let call = async_span!("call", tool = "deploy", outcome: str = _);
    writer.seal().unwrap();
    drain.drain(&mut writer);
    let read = finish(writer);
    let spans = async_spans(&read);
    let (_, (start, end), open) = spans.first().unwrap();
    assert_eq!((spans.len(), open.end), (1, AsyncEnd::Open), "the one span, still open");
    assert!(start < end, "over the time until the finish");
    assert_eq!(
        open.mark.callsite,
        named(&read.callsites(), "call").id,
        "its callsite is defined"
    );
    assert!(!open.mark.args.is_empty(), "with the fields it was opened with");
    let listed = logweaver_testkit::keyed::values(&read.r, tracks::OPEN_SPANS).unwrap();
    assert_eq!(listed, (Vec::new(), true), "no key is left: the run was finished");
    end_span!(call, outcome = "late");
}

/// Each seal puts the spans open since the last one, and a key goes with its span's end.
#[test]
fn the_open_spans_are_listed_at_each_seal() {
    let (mut writer, mut drain) = started(Settings::default());
    let first = async_span!("call", outcome: str = _);
    let second = async_span!("call", outcome: str = _);
    let id = first.id().unwrap();
    writer.seal().unwrap();
    writer.seal().unwrap();
    end_span!(first, outcome = "done");
    drain.drain(&mut writer);
    end_span!(second, outcome = "done");
    writer.seal().unwrap();
    drain.drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);
    let puts = read.puts(tracks::OPEN_SPANS);
    assert_eq!(puts.len(), 4, "each put once and deleted once: {puts:?}");
    let spans = async_spans(&read);
    assert_eq!(spans.len(), 2, "both written once");
    assert!(
        spans.iter().any(|(_, _, m)| m.mark.seq == id.seq),
        "the first under its id"
    );
}

/// The open spans `values` holds, read: for the test that kills a process.
pub fn open_items<'a>(values: impl Iterator<Item = &'a [u8]>) -> Vec<OpenSpanItemOwned> {
    values
        .map(|v| OpenSpanItemOwned::from_ww_bytes_owned(v).unwrap())
        .collect()
}
