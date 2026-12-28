//! A writer into a run of an open store: read while it writes, bounded, closed when dropped.

use std::sync::Arc;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{CloseAs, MemoryBound, Refused, Store, StoreError, StoreOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::{Count, Magnitude};
use logweaver::{Settings, StoreRun, Writer, tracks};
use logweaver_core::{LossOwned, MarkItemOwned};
use logweaver_marks::{Drain, Filter, Level, event, set_filter, span};
use logweaver_testkit::run::{options, record};
use shrink_wrap::prelude::*;

use crate::common::dimension;

fn store(bound: MemoryBound) -> Arc<Store> {
    Arc::new(Store::memory(StoreOptions::deterministic(), bound).unwrap())
}

fn writer(store: &Arc<Store>, settings: Settings) -> Writer<StoreRun> {
    Writer::in_store(Arc::clone(store), &record(), options(), settings).unwrap()
}

/// The run's one lane at `depth`, read through the store: its id and its marks still held.
fn lane(store: &Store, run: RunId, depth: &str) -> (TrackId, Vec<MarkItemOwned>) {
    let read = store.read_run(run).unwrap();
    let (id, _) = read
        .events
        .tracks()
        .find(|(_, d)| d.is_some_and(|d| dimension(d, tracks::DEPTH).as_deref() == Some(depth)))
        .unwrap();
    let items = read.events.items(id, None).unwrap().items;
    let marks = items
        .iter()
        .map(|i| MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap());
    (id, marks.collect())
}

fn losses(store: &Store, run: RunId) -> Vec<LossOwned> {
    let read = store.read_run(run).unwrap();
    let track = read
        .events
        .tracks()
        .find(|(_, d)| d.is_some_and(|d| d.label == tracks::LOSSES));
    let Some((id, _)) = track else { return Vec::new() };
    let items = read.events.items(id, None).unwrap().items;
    items
        .iter()
        .map(|i| LossOwned::from_ww_bytes_owned(&i.payload).unwrap())
        .collect()
}

/// How often the run was closed, and whether its last close aborted it.
fn closes(store: &Store, run: RunId) -> (u64, bool) {
    let state = store.project().state();
    state.runs.get(&run).map(|r| (r.closes, r.aborted)).unwrap()
}

#[test]
fn a_live_run_is_read_from_the_store_it_is_written_into() {
    set_filter(Filter::up_to(Level::Trace));
    let store = store(MemoryBound::default());
    let mut writer = writer(&store, Settings::default());
    let run = writer.run().id();
    let mut drain = Drain::new();
    for marks in 1..=3 {
        {
            let _outer = span!("frame");
            event!("inside");
        }
        drain.drain(&mut writer);
        writer.seal().unwrap();
        assert_eq!(
            lane(&store, run, "0").1.len(),
            marks,
            "the spans so far, the writer still writing"
        );
        assert_eq!(lane(&store, run, "1").1.len(), marks);
    }
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    writer.finish().unwrap().close(CloseAs::Closed).unwrap();
    assert_eq!(lane(&store, run, "0").1.len(), 3, "the store reads the closed run on");
}

#[test]
fn a_long_trace_drops_its_oldest_and_tells_what_was_lost() {
    const BOUND: u64 = 1 << 20;
    set_filter(Filter::up_to(Level::Trace));
    let store = store(MemoryBound::dropping(BOUND));
    let mut writer = writer(
        &store,
        Settings {
            depth_max: 1,
            ..Settings::default()
        },
    );
    let run = writer.run().id();
    let mut drain = Drain::new();
    // the loss comes first, so the piece that told of it goes
    {
        let _outer = span!("outer");
        event!("too.deep");
    }
    drain.drain(&mut writer);
    writer.seal().unwrap();
    let mut written = 1_u64;
    while store.memory_held().unwrap().unwrap().dropped_pieces < 4 {
        assert!(written < 1_000_000, "the bound drops within a million marks");
        for _ in 0..1000 {
            event!("tick");
        }
        written = written.checked_add(1000).unwrap();
        drain.drain(&mut writer);
        writer.seal().unwrap();
        let held = store.memory_held().unwrap().unwrap().bytes;
        // the store's promise: the bound and the piece being written, an eighth of it and its head
        assert!(held <= BOUND + BOUND / 4, "{held} bytes held");
    }

    let (id, kept) = lane(&store, run, "0");
    let dropped = store
        .read_run(run)
        .unwrap()
        .events
        .dropped(id)
        .unwrap()
        .unwrap()
        .items
        .end;
    assert!(dropped > 0, "the oldest marks went");
    assert_eq!(
        dropped.checked_add(u64::try_from(kept.len()).unwrap()).unwrap(),
        written,
        "every mark is held or counted"
    );
    let told = losses(&store, run);
    assert!(!told.is_empty(), "the count outlives the piece it was first written in");
    assert!(
        told.iter().all(|l| *l == LossOwned::Writer { records: Count::new(1) }),
        "{told:?}"
    );
}

#[test]
fn a_dropped_writer_closes_its_run_in_the_store() {
    set_filter(Filter::up_to(Level::Trace));
    let store = store(MemoryBound::default());
    let mut writer = writer(&store, Settings::default());
    let run = writer.run().id();
    event!("last");
    Drain::new().drain(&mut writer);
    assert_eq!(closes(&store, run), (0, false), "open while written");
    drop(writer);
    assert_eq!(closes(&store, run), (1, false), "closed by the drop");
    assert_eq!(lane(&store, run, "0").1.len(), 1, "the drop sealed what was drained");
    assert_eq!(logweaver::drop_failures().get(), 0);
}

#[test]
fn a_run_with_a_track_still_held_refuses_to_close_and_the_drop_aborts_it() {
    let store = store(MemoryBound::default());
    let mut run = writer(&store, Settings::default()).finish().unwrap();
    let id = run.id();
    let number = run.next_track_number().unwrap();
    let own = Clock::with_tick_resolution(
        ClockKey(77),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "own".into(),
    )
    .unwrap();
    let clock = run.add_clock(&own).unwrap();
    let def = eventfull_store::map_track_def(number, clock, own.key(), logweaver::UTC_CLOCK);
    let held = run.add_events_track(&def).unwrap();
    let refused = run.close(CloseAs::Closed);
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::TrackHeld { .. }))),
        "{refused:?}"
    );
    assert_eq!(closes(&store, id), (0, false), "a refused close changes nothing");
    drop(run);
    assert!(closes(&store, id).1, "the drop aborted it");
    drop(held);
}
