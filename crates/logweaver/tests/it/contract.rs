//! What a trace panel reads from a written run: a lane per thread and depth, the callsites, the clocks, the bundle.

use std::collections::BTreeSet;

use eventfull_core::{Ends, EventsDef};
use exact_units::Millis;
use logweaver::{HOST_CLOCK, MARKS_CLOCK, Settings, UTC_CLOCK};
use logweaver_core::{ArgKind, MarkKind};
use logweaver_marks::{Drain, Draining, Filter, Level, event, info, set_filter, span};
use shrink_wrap::prelude::*;
use ww_tape::{ItemsOwned, TrackKindOwned};

use crate::common::{finish, memory_writer, named};

/// Thread `render` opens `frame`, in it `draw`, in that logs `draw {n}`; thread `worker` marks `job.done`.
fn record_two_threads() {
    let render = std::thread::Builder::new().name("render".to_owned());
    let render = render.spawn(|| {
        let _frame = span!("frame");
        let _draw = span!(Level::Debug, "draw");
        info!("draw {n}", n: u64 = 3);
    });
    render.unwrap().join().unwrap();
    let worker = std::thread::Builder::new().name("worker".to_owned());
    worker.spawn(|| event!("job.done")).unwrap().join().unwrap();
}

#[test]
fn a_lane_per_thread_and_depth_holds_spans_of_mark_items() {
    set_filter(Filter::up_to(Level::Trace));
    record_two_threads();
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);
    let lanes = read.lanes();
    let found: BTreeSet<(String, u16)> = lanes.iter().map(|l| (l.thread.clone(), l.depth)).collect();
    let want = [("render", 0), ("render", 1), ("render", 2), ("worker", 0)];
    let want: BTreeSet<(String, u16)> = want.iter().map(|(t, d)| ((*t).to_owned(), *d)).collect();
    assert_eq!(found, want, "a lane per thread and depth, named by its dimensions");
    let host = read
        .r
        .described()
        .clocks
        .iter()
        .find(|(_, c)| c.key() == HOST_CLOCK)
        .unwrap();
    for lane in &lanes {
        let def = &lane.def;
        let spans = TrackKindOwned::Events(EventsDef {
            ends: Ends::Spans,
            flags: false,
        });
        assert_eq!(def.kind, spans, "{}: spans", def.label);
        let ty = match &def.items {
            ItemsOwned::ShrinkWrap(ty) => Some(ty),
            _ => None,
        };
        let ty = ty.unwrap();
        assert_eq!(ty.path, "MarkItem", "{}: of MarkItem", def.label);
        assert_eq!(ty.krate.crate_id, "logweaver_core", "{}: of logweaver_core", def.label);
        assert_eq!(
            ty.bundle,
            logweaver_core::SOURCE_API_HASH,
            "{}: in the bundle the run holds",
            def.label
        );
        assert_eq!(def.clock.get(), *host.0, "{}: on the host clock", def.label);
        assert_eq!(lane.items.len(), 1, "{}: one record", def.label);
    }
}

#[test]
fn a_record_names_its_callsite_and_nests_in_its_parent() {
    set_filter(Filter::up_to(Level::Trace));
    record_two_threads();
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    let defs = read.callsites();
    let lanes = read.lanes();
    let at = |depth: u16| {
        let lane = lanes.iter().find(|l| l.thread == "render" && l.depth == depth).unwrap();
        lane.items.first().unwrap().clone()
    };
    let (frame, draw, line) = (at(0), at(1), at(2));
    assert_eq!(frame.2.callsite, named(&defs, "frame").id, "the outer span");
    assert_eq!(draw.2.callsite, named(&defs, "draw").id, "the inner span");
    assert_eq!(line.2.callsite, named(&defs, "draw {n}").id, "the log line");
    assert!(
        frame.0 <= draw.0 && draw.1 <= frame.1,
        "draw within frame: {frame:?} {draw:?}"
    );
    assert!(
        draw.0 <= line.0 && line.1 <= draw.1,
        "the line within draw: {draw:?} {line:?}"
    );
    assert_eq!(line.0, line.1, "an instant has no duration");
    let def = named(&defs, "draw {n}");
    assert_eq!(def.kind, MarkKind::Instant, "a log line is an instant");
    let fields: Vec<(&str, ArgKind)> = def.fields.iter().map(|f| (f.name.as_str(), f.kind)).collect();
    assert_eq!(fields, [("n", ArgKind::U64)], "its field");
    assert!(!line.2.args.is_empty(), "its argument");
    assert_eq!(named(&defs, "frame").kind, MarkKind::Span, "a span");
}

#[test]
fn a_callsite_is_defined_once() {
    set_filter(Filter::up_to(Level::Trace));
    let mut writer = memory_writer(Settings::default());
    for _ in 0..3 {
        event!("tick");
        Drain::new().drain(&mut writer);
    }
    let read = finish(writer);
    let defs = read.callsites();
    assert_eq!(defs.iter().filter(|d| d.name == "tick").count(), 1, "one definition");
    let puts = read.puts(logweaver::tracks::CALLSITES);
    assert_eq!(puts.len(), defs.len(), "each callsite put once: {} puts", puts.len());
    let lane = read.lanes().into_iter().find(|l| l.depth == 0).unwrap();
    assert_eq!(lane.items.len(), 3, "three records");
}

#[test]
fn the_lanes_are_on_the_host_clock_mapped_from_the_marks() {
    set_filter(Filter::up_to(Level::Trace));
    event!("on.the.clocks");
    let mut writer = memory_writer(Settings::default());
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    let described = read.r.described();
    let number = |key| *described.clocks.iter().find(|(_, c)| c.key() == key).unwrap().0;
    let (host, marks) = (number(HOST_CLOCK), number(MARKS_CLOCK));
    assert_eq!(HOST_CLOCK.0, 0x4057, "the host clock's key");
    assert!(
        described.maps.contains_key(&(marks, host)),
        "the marks' clock mapped onto the host's"
    );
}

/// The wall time now, in ns since the Unix epoch.
fn utc_now() -> i64 {
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap();
    i64::try_from(since.as_nanos()).unwrap()
}

/// CAP-22: the run holds a map from the host clock to UTC, read at the writer's start: a mark
/// taken before the writer began is dated between the wall times read around it.
#[test]
fn the_host_clock_is_mapped_to_utc_from_the_marks_epoch() {
    set_filter(Filter::up_to(Level::Trace));
    let before = utc_now();
    event!("dated");
    let mut writer = memory_writer(Settings::default());
    let after = utc_now();
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    let (_, def) = read
        .tracks()
        .into_iter()
        .find(|(_, d)| d.label == eventfull_store::MAP_TRACK_LABEL)
        .unwrap();
    let dims = def.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
    let pair = eventfull_core::map_track_pair(def.key.get(), dims);
    assert_eq!(pair, Some((HOST_CLOCK, UTC_CLOCK)), "from the host clock to UTC");
    let map = read.labelled(eventfull_store::MAP_TRACK_LABEL);
    assert_eq!(map.len(), 1, "one segment, read at the start");
    let segment = map.first().unwrap();
    let item = eventfull_core::MapItem::from_ww_bytes(&segment.payload).unwrap();
    assert_eq!(item.slope, eventfull_time::Ratio64::ONE, "host and UTC run at one rate");
    assert!(item.one_way, "a wall clock set back makes the map one-way");

    let lane = read.lanes().into_iter().next().unwrap();
    let (mark, _, _) = *lane.items.first().unwrap();
    let dated = mark
        .checked_sub(segment.start)
        .and_then(|d| item.b0.0.checked_add(d))
        .unwrap();
    let error = i64::try_from(item.error).unwrap();
    let (earliest, latest) = (before.checked_sub(error).unwrap(), after.checked_add(error).unwrap());
    assert!(earliest <= dated, "{earliest} <= {dated}");
    assert!(dated <= latest, "{dated} <= {latest}");
}

#[test]
fn the_run_carries_the_bundle_of_its_types() {
    let read = finish(memory_writer(Settings::default()));
    let bundles = &read.r.described().bundles;
    assert!(
        bundles.iter().any(|b| b.as_slice() == logweaver_core::SOURCE_API_HASH),
        "the bundle of logweaver_core, so the run decodes without logweaver's crates: {bundles:?}"
    );
}

#[test]
fn draining_writes_into_the_run() {
    set_filter(Filter::up_to(Level::Trace));
    let draining = Draining::start(memory_writer(Settings::default()), Millis::new(3_600_000)).unwrap();
    event!("drained.by.thread");
    let writer = draining.stop().unwrap();
    let read = finish(writer);
    let defs = read.callsites();
    let id = named(&defs, "drained.by.thread").id;
    let records: usize = read
        .lanes()
        .iter()
        .map(|l| l.items.iter().filter(|i| i.2.callsite == id).count())
        .sum();
    assert_eq!(records, 1, "the last drain at the stop wrote it");
}
