//! The lanes of a run whose threads come and go: a thread that ended gives its lanes to a later one.

use std::sync::mpsc;
use std::thread::{Builder, JoinHandle};

use exact_units::Count;
use logweaver::{Settings, Writer};
use logweaver_marks::{Drain, Filter, Level, event, set_filter, set_target_budget, span};

use crate::common::{Lane, Read, finish, memory_writer, named};

/// A writer of a run of at most `lanes_max` lanes, and a drain, every mark recorded.
fn capture(lanes_max: u32) -> (Writer, Drain) {
    set_filter(Filter::up_to(Level::Trace));
    let settings = Settings {
        lanes_max,
        ..Settings::default()
    };
    (memory_writer(settings), Drain::new())
}

/// Runs `work` on a new unnamed thread and waits for its end.
fn on_a_thread(work: impl FnOnce() + Send + 'static) {
    std::thread::spawn(work).join().unwrap();
}

/// Runs `work` on a new thread named `name`.
fn on(name: &str, work: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    Builder::new().name(name.to_owned()).spawn(work).unwrap()
}

/// Finishes `writer` and reads its run, which lost nothing on the way: no mark, and no record of the writer's.
fn whole(writer: Writer) -> Read {
    assert_eq!(writer.lost(), Count::new(0), "{:?}", writer.failure());
    let read = finish(writer);
    assert_eq!(read.losses(), []);
    read
}

/// How many marks named `name` the run's lanes hold.
fn count(read: &Read, name: &str) -> usize {
    let id = named(&read.callsites(), name).id;
    let lanes = read.lanes();
    let marks = lanes.iter().flat_map(|l| &l.items);
    marks.filter(|(_, _, m)| m.callsite == id).count()
}

/// Each lane's thread and depth, sorted.
fn names(lanes: &[Lane]) -> Vec<(&str, u16)> {
    let mut names: Vec<_> = lanes.iter().map(|l| (l.thread.as_str(), l.depth)).collect();
    names.sort_unstable();
    names
}

/// Asserts that no two items of a lane overlap.
fn assert_apart(lanes: &[Lane]) {
    for lane in lanes {
        for pair in lane.items.windows(2) {
            if let [(_, end, _), (start, _, _)] = pair {
                assert!(end <= start, "{} {}: {end} is past {start}", lane.thread, lane.depth);
            }
        }
    }
}

#[test]
fn the_newest_thread_is_in_the_run_after_more_threads_than_lanes() {
    let (mut writer, mut drain) = capture(4);
    let threads = 100_usize;
    for _ in 0..threads {
        on_a_thread(|| {
            let _unit = span!("unit");
            event!("chunk");
        });
        drain.drain(&mut writer);
    }
    on_a_thread(|| drop(span!("newest")));
    drain.drain(&mut writer);

    let read = whole(writer);
    let counts = ["unit", "chunk", "newest"].map(|name| count(&read, name));
    assert_eq!(counts, [threads, threads, 1]);
    assert_eq!(names(&read.lanes()), [("shared", 0), ("shared", 1)]);
}

#[test]
fn a_thread_that_ended_with_records_queued_keeps_them_and_a_later_one_follows_it() {
    let (mut writer, mut drain) = capture(8);
    let (go, wait) = mpsc::channel();
    let (drained, seen) = mpsc::channel();
    let first = on("worker", move || {
        drop(span!("first.drained"));
        drained.send(()).unwrap();
        wait.recv().unwrap();
        let _outer = span!("first.queued");
        event!("first.inside");
    });
    seen.recv().unwrap();
    drain.drain(&mut writer);
    // It ends with records no drain took, and the second thread runs whole before the next drain
    go.send(()).unwrap();
    first.join().unwrap();
    on("worker", || {
        let _outer = span!("second");
        event!("second.inside");
    })
    .join()
    .unwrap();
    drain.drain(&mut writer);

    let read = whole(writer);
    for name in [
        "first.drained",
        "first.queued",
        "first.inside",
        "second",
        "second.inside",
    ] {
        assert_eq!(count(&read, name), 1, "{name}");
    }
    let lanes = read.lanes();
    assert_eq!(
        names(&lanes),
        [("worker", 0), ("worker", 1)],
        "one set of lanes for both"
    );
    assert_apart(&lanes);
}

#[test]
fn a_thread_that_started_before_another_ended_does_not_take_its_lanes() {
    let (mut writer, mut drain) = capture(8);
    let (go, wait) = mpsc::channel::<()>();
    let (began, seen) = mpsc::channel();
    let (end, ending) = mpsc::channel::<()>();
    let first = on("worker", move || {
        let _long = span!("long");
        began.send(()).unwrap();
        wait.recv().unwrap();
    });
    seen.recv().unwrap();
    let (began, seen) = mpsc::channel();
    let second = on("worker", move || {
        let _beside = span!("beside");
        began.send(()).unwrap();
        ending.recv().unwrap();
    });
    seen.recv().unwrap();
    go.send(()).unwrap();
    first.join().unwrap();
    // The first thread's set is free before the second one's first record comes
    drain.drain(&mut writer);
    end.send(()).unwrap();
    second.join().unwrap();
    drain.drain(&mut writer);

    let lanes = whole(writer).lanes();
    assert_eq!(names(&lanes), [("worker", 0), ("worker #2", 0)]);
}

#[test]
fn a_thread_takes_the_lanes_of_its_own_name() {
    let (mut writer, mut drain) = capture(64);
    for name in ["reader", "worker", "reader", "worker"] {
        on(name, || drop(span!("step"))).join().unwrap();
        drain.drain(&mut writer);
    }
    let lanes = whole(writer).lanes();
    assert_eq!(names(&lanes), [("reader", 0), ("worker", 0)]);
    assert!(lanes.iter().all(|l| l.items.len() == 2), "{lanes:?}");
}

#[test]
fn threads_of_ever_new_names_share_lanes_once_the_named_ones_are_many() {
    let (mut writer, mut drain) = capture(8);
    let threads = 100_usize;
    for n in 0..threads {
        on(&format!("job {n}"), || drop(span!("job"))).join().unwrap();
        drain.drain(&mut writer);
    }
    let read = whole(writer);
    assert_eq!(count(&read, "job"), threads);
    let lanes = read.lanes();
    let kept = ["job 0", "job 1", "job 2", "job 3", "shared"].map(|name| (name, 0));
    assert_eq!(names(&lanes), kept, "half of the lanes keep their names");
}

/// A service that ran for weeks: more threads than the default limits hold lanes for, many times over.
#[test]
fn a_run_of_100_000_units_holds_the_newest() {
    let (mut writer, mut drain) = capture(Settings::default().lanes_max);
    // The units of weeks run in seconds here: more bytes than a target's budget of a second
    set_target_budget(None);
    let units = 100_000_usize;
    for n in 0..units {
        on_a_thread(|| {
            let _unit = span!("unit");
            event!("chunk");
        });
        // As a drain every so often meets many threads that ended since
        if n % 50 == 0 {
            drain.drain(&mut writer);
        }
    }
    on_a_thread(|| drop(span!("newest")));
    drain.drain(&mut writer);

    let read = whole(writer);
    let counts = ["unit", "chunk", "newest"].map(|name| count(&read, name));
    assert_eq!(counts, [units, units, 1]);
    assert_eq!(names(&read.lanes()), [("shared", 0), ("shared", 1)]);
}
