//! The drain: callsites before records, full buffers, ended threads, gauges and the draining thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use exact_units::{Bytes, Millis};
use logweaver_marks::fakes::Collect;
use logweaver_marks::{
    Callsite, Drain, Draining, Filter, Gauge, Level, instant, pull, set_filter, set_thread_buffer, span,
};

static WORK: Callsite = Callsite::span("test.work");
static STEP: Callsite = Callsite::instant("test.step");
static QUEUED: Gauge = Gauge::new("test.queued");

#[test]
fn callsites_are_handed_once_and_before_their_records() {
    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    drop(span(&WORK));
    instant(&STEP);
    let mut first = Collect::default();
    drain.drain(&mut first);
    let names: Vec<&str> = first.callsites.iter().map(|(_, c)| c.name()).collect();
    assert_eq!(names, ["test.work", "test.step"], "in the order of their first marks");
    for (i, step) in first.order.iter().enumerate() {
        if let Err(id) = step {
            let handed = first.order.iter().take(i).any(|s| *s == Ok(*id));
            assert!(
                handed,
                "callsite {id:?} handed before its record at {i}: {:?}",
                first.order
            );
        }
    }

    drop(span(&WORK));
    let mut second = Collect::default();
    drain.drain(&mut second);
    assert!(
        second.callsites.is_empty(),
        "handed once per drain: {:?}",
        second.callsites
    );
    assert_eq!(second.marks.len(), 1, "the new record only");
}

#[test]
fn a_full_buffer_drops_records_and_counts_them() {
    set_filter(Filter::up_to(Level::Trace));
    set_thread_buffer(Bytes::new(64 * 10));
    let made = 100_u64;
    std::thread::spawn(move || {
        for _ in 0..made {
            drop(span(&WORK));
        }
    })
    .join()
    .unwrap();
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    assert_eq!(sink.threads.len(), 1, "one thread: {:?}", sink.threads);
    let (_, _, dropped) = sink.threads.first().unwrap();
    let kept = u64::try_from(sink.marks.len()).unwrap();
    assert!(kept > 0, "the buffer took records until full");
    assert_eq!(
        kept.checked_add(dropped.get()),
        Some(made),
        "every record is kept or counted as dropped"
    );
    assert_eq!(
        logweaver_marks::counts().dropped,
        *dropped,
        "and the process counts them too"
    );
}

#[test]
fn an_ended_thread_is_let_go_after_its_last_records() {
    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    drain.drain(&mut Collect::default());
    let before = drain.threads();
    std::thread::Builder::new()
        .name("worker".to_owned())
        .spawn(|| drop(span(&WORK)))
        .unwrap()
        .join()
        .unwrap();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    let names: Vec<&str> = sink.threads.iter().map(|(_, name, _)| name.as_str()).collect();
    assert_eq!(names, ["worker"], "the ended thread's records are handed on");
    assert_eq!(drain.threads(), before.checked_add(1).unwrap(), "visited once more");
    drain.drain(&mut Collect::default());
    assert_eq!(drain.threads(), before, "then let go");
}

#[test]
fn gauges_are_read_at_each_drain() {
    QUEUED.add(5);
    QUEUED.sub(2);
    let depth = Arc::new(AtomicI64::new(7));
    let read = Arc::clone(&depth);
    let pulled = pull("test.depth", move || read.load(Ordering::Relaxed));
    let mut drain = Drain::new();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    let got: Vec<(&str, i64)> = sink.gauges.iter().map(|(_, name, value)| (*name, *value)).collect();
    assert_eq!(got, [("test.queued", 3), ("test.depth", 7)], "set and pulled");
    assert_eq!(
        sink.drained,
        [(sink.marks.len(), 2)],
        "the drain's end is told once, after the records and gauges"
    );

    depth.store(9, Ordering::Relaxed);
    drop(pulled);
    QUEUED.set(1);
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    let got: Vec<(&str, i64)> = sink.gauges.iter().map(|(_, name, value)| (*name, *value)).collect();
    assert_eq!(got, [("test.queued", 1)], "a dropped handle is read no more");
}

#[test]
fn draining_hands_everything_on_by_its_stop() {
    set_filter(Filter::up_to(Level::Trace));
    let draining = Draining::start(Collect::default(), Millis::new(1)).unwrap();
    for _ in 0..10 {
        drop(span(&WORK));
    }
    let sink = draining.stop().unwrap();
    assert_eq!(sink.of_callsite(&WORK).count(), 10, "the last drain takes what is left");
    let drain_thread = sink.threads.iter().any(|(_, name, _)| name == "logweaver drain");
    assert!(!drain_thread, "the drain thread records nothing of its own");
}
