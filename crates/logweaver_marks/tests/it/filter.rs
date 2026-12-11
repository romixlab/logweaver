//! The filter: targets and levels selected, cached decisions replaced, replaces while threads mark.

use std::sync::Barrier;
use std::sync::atomic::{AtomicU8, Ordering};
use std::thread;

use exact_units::Bytes;
use logweaver_marks::fakes::Collect;
use logweaver_marks::{
    CALLSITES_MAX, Callsite, Drain, FILTER_CHANGES_MAX, Filter, FilterOrigin, Level, counts, debug, filter, instant,
    max_level, on_replace, set_filter, set_filter_from, set_thread_buffer, span,
};

static READ: Callsite = Callsite::span("tape.read").at("ww_tape::read", file!(), line!());
static READ_PIECE: Callsite =
    Callsite::span("tape.piece")
        .with_level(Level::Trace)
        .at("ww_tape::read::piece", file!(), line!());
static WRITE: Callsite = Callsite::span("tape.write")
    .with_level(Level::Debug)
    .at("ww_tape::write", file!(), line!());
static STORE: Callsite =
    Callsite::instant("store.seal")
        .with_level(Level::Debug)
        .at("eventfull_store", file!(), line!());
static APP: Callsite = Callsite::span("app.frame").at("app", file!(), line!());

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

fn mark_all() {
    drop(span(&READ));
    drop(span(&READ_PIECE));
    drop(span(&WRITE));
    instant(&STORE);
    drop(span(&APP));
}

/// The names of the callsites `sink` holds records of, sorted.
fn recorded(sink: &Collect) -> Vec<&'static str> {
    let mut names: Vec<&str> = [&READ, &READ_PIECE, &WRITE, &STORE, &APP]
        .into_iter()
        .filter(|c| sink.of_callsite(c).count() > 0)
        .map(|c| c.name())
        .collect();
    names.sort_unstable();
    names
}

#[test]
fn directives_select_callsites_by_target_and_level() {
    set_filter("warn,ww_tape::read=trace,ww_tape=info,eventfull_store".parse().unwrap());
    mark_all();
    assert_eq!(
        recorded(&drained()),
        ["store.seal", "tape.piece", "tape.read"],
        "read and its module at trace, the store at every level; write's debug past info, the app's info past warn"
    );
}

#[test]
fn a_replace_decides_seen_callsites_again() {
    set_filter(Filter::OFF);
    mark_all();
    assert!(recorded(&drained()).is_empty(), "every callsite seen while off");

    set_filter("ww_tape=debug".parse().unwrap());
    mark_all();
    assert_eq!(
        recorded(&drained()),
        ["tape.read", "tape.write"],
        "turned on by the replace"
    );

    set_filter("info,ww_tape=off".parse().unwrap());
    mark_all();
    assert_eq!(
        recorded(&drained()),
        ["app.frame"],
        "ww_tape turned off, the default on"
    );

    set_filter(Filter::OFF);
    mark_all();
    assert!(recorded(&drained()).is_empty(), "off again");
}

#[test]
fn macros_filter_by_their_module_path() {
    set_filter("it::marks=trace".parse().unwrap());
    debug!("another module's target");
    assert!(drained().marks.is_empty(), "this module is it::filter");

    set_filter("it::filter=debug".parse().unwrap());
    debug!("this module's target");
    assert_eq!(drained().marks.len(), 1, "selected by its module path");
}

#[test]
fn the_filter_in_force_and_its_max_level_are_read_back() {
    assert_eq!(filter(), Filter::OFF, "off until the first set_filter");
    assert_eq!(max_level(), None, "nothing selected");
    let set: Filter = "warn,a=debug".parse().unwrap();
    set_filter(set.clone());
    assert_eq!(filter(), set, "the filter set");
    assert_eq!(max_level(), Some(Level::Debug), "the finest of its directives");
}

static HOOK_SAW: AtomicU8 = AtomicU8::new(0);

fn hook() {
    HOOK_SAW.store(max_level().map_or(0, Level::rank), Ordering::Relaxed);
}

#[test]
fn hooks_run_after_each_replace_and_see_the_new_filter() {
    on_replace(hook);
    set_filter(Filter::up_to(Level::Warn));
    assert_eq!(HOOK_SAW.load(Ordering::Relaxed), Level::Warn.rank(), "after the first");
    set_filter(Filter::OFF);
    assert_eq!(HOOK_SAW.load(Ordering::Relaxed), 0, "after the second");
}

static RACE: Callsite = Callsite::span("race.span").at("race", file!(), line!());

/// Marks of the spans `threads` threads make between barriers.
const MARKS_PER_THREAD: u32 = 1_000;

#[test]
fn a_replace_while_threads_mark_holds_once_they_synchronize() {
    let threads = 4;
    set_thread_buffer(Bytes::new(16 << 20));
    let on: Filter = "race=trace".parse().unwrap();
    let paused = Barrier::new(threads + 1);
    let replaced = Barrier::new(threads + 1);
    let marked = Barrier::new(threads + 1);
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                // Marks while the main thread replaces the filter over and over.
                for _ in 0..MARKS_PER_THREAD * 5 {
                    drop(span(&RACE));
                }
                for _ in 0..2 {
                    paused.wait();
                    replaced.wait();
                    for _ in 0..MARKS_PER_THREAD {
                        drop(span(&RACE));
                    }
                    marked.wait();
                }
            });
        }
        for i in 0..200 {
            set_filter(if i % 2 == 0 { on.clone() } else { Filter::OFF });
        }
        paused.wait();
        drained();
        set_filter(on.clone());
        replaced.wait();
        marked.wait();
        let made = u64::from(MARKS_PER_THREAD) * u64::try_from(threads).unwrap();
        assert_eq!(
            drained().of_callsite(&RACE).count(),
            usize::try_from(made).unwrap(),
            "every mark after the replace to on"
        );
        paused.wait();
        set_filter(Filter::OFF);
        replaced.wait();
        marked.wait();
        assert_eq!(
            drained().of_callsite(&RACE).count(),
            0,
            "no mark after the replace to off"
        );
    });
    assert_eq!(counts().dropped.get(), 0, "no record dropped");
}

#[test]
fn a_callsite_past_callsites_max_is_lost_and_counted() {
    set_filter(Filter::up_to(Level::Trace));
    let callsites: Vec<&'static Callsite> = (0..=CALLSITES_MAX)
        .map(|_| &*Box::leak(Box::new(Callsite::instant("test.many"))))
        .collect();
    for callsite in &callsites {
        instant(callsite);
    }
    let last = callsites.last().unwrap();
    assert!(!last.is_on(), "past CALLSITES_MAX");
    assert_eq!(counts().unregistered.get(), 1, "its mark counted");
    set_filter(Filter::up_to(Level::Trace));
    instant(last);
    assert_eq!(counts().unregistered.get(), 2, "lost after a replace too");
}

#[test]
fn each_replace_reaches_the_sink_once_with_its_time_and_origin() {
    let mut drain = Drain::new();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    assert!(sink.filters.is_empty(), "nothing while the filter was never set");

    let first: Filter = "info".parse().unwrap();
    let second: Filter = "warn,ww_tape=trace".parse().unwrap();
    set_filter(first.clone());
    set_filter_from(second.clone(), FilterOrigin::Remote);
    drain.drain(&mut sink);
    let handed: Vec<_> = sink
        .filters
        .iter()
        .map(|c| (c.seq.get(), c.filter.clone(), c.origin))
        .collect();
    assert_eq!(
        handed,
        [(1, first, FilterOrigin::Call), (2, second, FilterOrigin::Remote)],
        "both changes, in order"
    );
    let times: Vec<_> = sink.filters.iter().map(|c| c.at).collect();
    assert!(times.is_sorted(), "times in order: {times:?}");

    drain.drain(&mut sink);
    assert_eq!(sink.filters.len(), 2, "a change is handed once");
}

#[test]
fn a_new_drain_is_handed_the_filter_in_force() {
    set_filter("info".parse().unwrap());
    set_filter("debug".parse().unwrap());
    let sink = drained();
    let handed: Vec<_> = sink
        .filters
        .iter()
        .map(|c| (c.seq.get(), c.filter.to_string()))
        .collect();
    assert_eq!(handed, [(2, "debug".to_owned())], "the latest only");
}

#[test]
fn changes_past_the_max_between_drains_leave_a_gap() {
    let mut drain = Drain::new();
    set_filter(Filter::up_to(Level::Info));
    drain.drain(&mut Collect::default());
    let past = FILTER_CHANGES_MAX + 2;
    for i in 0..past {
        set_filter(if i % 2 == 0 {
            Filter::up_to(Level::Debug)
        } else {
            Filter::OFF
        });
    }
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    assert_eq!(sink.filters.len(), FILTER_CHANGES_MAX, "the latest kept");
    let seqs: Vec<u64> = sink.filters.iter().map(|c| c.seq.get()).collect();
    let last = u64::try_from(past).unwrap() + 1;
    assert_eq!(seqs.last(), Some(&last), "up to the latest");
    assert_eq!(
        seqs.first(),
        Some(&(last + 1 - u64::try_from(FILTER_CHANGES_MAX).unwrap())),
        "a gap after 1"
    );
}
