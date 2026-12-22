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

#[test]
fn a_thread_s_end_is_told_once_after_its_last_records() {
    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    let worker = std::thread::spawn(|| drop(span(&WORK)));
    worker.join().unwrap();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    drain.drain(&mut sink);
    let [(ended, marks)] = <[_; 1]>::try_from(sink.ended.clone()).unwrap();
    assert_eq!(sink.marks.first().map(|m| m.id.thread), Some(ended.id));
    assert_eq!(marks, 1, "its record came before");

    std::thread::spawn(|| drop(span(&WORK))).join().unwrap();
    drain.drain(&mut sink);
    let later = sink.marks.last().unwrap();
    assert!(later.id.thread.get() >= ended.later, "it started after the end");
    let first_end = sink.marks.first().unwrap().end;
    assert!(later.start >= first_end, "and so did its marks");
}

#[test]
fn a_thread_that_marks_before_another_ends_is_numbered_below_its_later_ones() {
    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (began, seen) = std::sync::mpsc::channel();
    let first = std::thread::spawn(move || {
        drop(span(&WORK));
        began.send(()).unwrap();
        wait.recv().unwrap();
    });
    seen.recv().unwrap();
    let (go_open, wait_open) = std::sync::mpsc::channel::<()>();
    let (began, seen) = std::sync::mpsc::channel();
    // Its span is open, not yet recorded, as the first thread ends
    let second = std::thread::spawn(move || {
        let _open = span(&WORK);
        began.send(()).unwrap();
        wait_open.recv().unwrap();
    });
    seen.recv().unwrap();
    go.send(()).unwrap();
    first.join().unwrap();
    go_open.send(()).unwrap();
    second.join().unwrap();

    let mut sink = Collect::default();
    drain.drain(&mut sink);
    let [(first, _), (second, _)] = <[_; 2]>::try_from(sink.ended).unwrap();
    assert!(second.id.get() < first.later, "{second:?} ran beside {first:?}");
}
