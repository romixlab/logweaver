//! Level boosts: a raise everywhere until its end, a raise inside the spans of one name, their changes handed on.
//!
//! A boost lasts minutes here, so the drains' own clock never reaches its end: each test ends it by giving
//! `end_boosts_due` the time it chooses.

use std::sync::mpsc;
use std::thread;

use exact_units::{Millis, Nanos, Seq};
use logweaver_marks::fakes::Collect;
use logweaver_marks::{
    ActiveBoost, BOOST_CHANGES_MAX, Boost, BoostChange, Callsite, Drain, Filter, FilterOrigin, Level, boost,
    boost_from, boosts, end_boost, end_boosts_due, filter, instant, max_level, max_level_boosted, selects, set_filter,
    span,
};

static READ: Callsite = Callsite::span("tape.read").at("ww_tape::read", file!(), line!());
static WRITE: Callsite = Callsite::span("tape.write")
    .with_level(Level::Debug)
    .at("ww_tape::write", file!(), line!());
static SEAL: Callsite =
    Callsite::instant("store.seal")
        .with_level(Level::Debug)
        .at("eventfull_store", file!(), line!());
static FRAME: Callsite = Callsite::span("app.frame").at("app", file!(), line!());

/// Long enough that no drain's clock reaches a boost's end during a test.
const LASTING: Millis<u64> = Millis::new(10 * 60 * 1000);

/// How many records of `callsite` `sink` holds.
fn count(sink: &Collect, callsite: &'static Callsite) -> usize {
    sink.of_callsite(callsite).count()
}

fn drained(drain: &mut Drain) -> Collect {
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    sink
}

/// The boost a change starts; `None` for an end.
fn started(change: &BoostChange) -> Option<&ActiveBoost> {
    match change {
        BoostChange::Start(active) => Some(active),
        BoostChange::End { .. } => None,
    }
}

/// A change's number: a start's is its boost's id.
fn seq_of(change: &BoostChange) -> u64 {
    match change {
        BoostChange::Start(active) => active.id.get(),
        BoostChange::End { seq, .. } => seq.get(),
    }
}

#[test]
fn a_boost_everywhere_raises_its_targets_until_its_end() {
    set_filter("info".parse().unwrap());
    let mut drain = Drain::new();
    drop(span(&WRITE));
    assert_eq!(count(&drained(&mut drain), &WRITE), 0, "debug past info");

    let id = boost(Boost::everywhere("ww_tape=debug".parse().unwrap(), LASTING)).unwrap();
    assert!(selects("ww_tape::write", Level::Debug), "raised");
    assert!(!selects("app", Level::Debug), "only its targets");
    assert_eq!(filter(), "info".parse().unwrap(), "the filter set stays");
    assert_eq!(max_level(), Some(Level::Debug));
    drop(span(&WRITE));
    drop(span(&FRAME));
    let sink = drained(&mut drain);
    assert_eq!((count(&sink, &WRITE), count(&sink, &FRAME)), (1, 1), "raised");
    assert_eq!(sink.boosts.len(), 1, "one start: {:?}", sink.boosts);
    let start = sink.boosts.first().unwrap();
    let active = started(start).unwrap();
    assert_eq!(active.id, id);
    assert_eq!(
        (active.until.get().checked_sub(active.since.get()), active.origin),
        (LASTING.get().checked_mul(1_000_000), FilterOrigin::Call)
    );
    assert_eq!(boosts(), std::slice::from_ref(active), "in force");

    end_boosts_due(Nanos::new(active.until.get().checked_sub(1).unwrap()));
    assert_eq!(boosts().len(), 1, "not due yet");
    end_boosts_due(active.until);
    assert!(boosts().is_empty(), "lapsed");
    assert!(!selects("ww_tape::write", Level::Debug), "the filter before is back");
    drop(span(&WRITE));
    let sink = drained(&mut drain);
    assert_eq!(count(&sink, &WRITE), 0, "off again");
    assert_eq!(sink.boosts.len(), 1, "one end: {:?}", sink.boosts);
    let end = sink.boosts.first().unwrap();
    assert_eq!(
        end,
        &BoostChange::End {
            seq: Seq::new(id.get().checked_add(1).unwrap()),
            at: active.until,
            boost: id,
            ended_by: None
        },
        "lapsed at the time due"
    );
}

#[test]
fn a_replace_under_a_boost_is_what_comes_back() {
    set_filter("warn".parse().unwrap());
    let id = boost(Boost::everywhere("app=trace".parse().unwrap(), LASTING)).unwrap();
    set_filter("debug,app=error".parse().unwrap());
    assert!(selects("app", Level::Trace), "the boost stays over the replace");
    assert!(selects("other", Level::Debug), "the replace in force");
    let until = boosts().first().unwrap().until;
    end_boosts_due(until);
    assert!(!selects("app", Level::Warn), "the replace, without the boost");
    assert!(selects("app", Level::Error));
    assert!(!end_boost(id, FilterOrigin::Call), "lapsed already");
}

#[test]
fn a_boost_ended_early_is_recorded_with_who_ended_it() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    drained(&mut drain);
    let id = boost_from(Boost::everywhere("app".parse().unwrap(), LASTING), FilterOrigin::Remote).unwrap();
    assert!(end_boost(id, FilterOrigin::Call));
    drop(span(&FRAME));
    let sink = drained(&mut drain);
    assert_eq!(count(&sink, &FRAME), 0, "ended");
    assert_eq!(sink.boosts.len(), 2, "{:?}", sink.boosts);
    let origin = sink.boosts.first().and_then(started).map(|a| a.origin);
    assert_eq!(origin, Some(FilterOrigin::Remote), "who started it");
    let ended_by = sink.boosts.last().and_then(|c| match c {
        BoostChange::End { boost, ended_by, .. } => Some((*boost, *ended_by)),
        BoostChange::Start(_) => None,
    });
    assert_eq!(ended_by, Some((id, Some(FilterOrigin::Call))), "who ended it");
}

#[test]
fn a_boost_inside_spans_raises_only_inside_them_on_their_thread() {
    set_filter("info".parse().unwrap());
    let mut drain = Drain::new();
    boost(Boost::in_spans(
        "tape.read",
        "eventfull_store=debug,ww_tape=trace".parse().unwrap(),
        LASTING,
    ))
    .unwrap();
    assert!(
        !selects("eventfull_store", Level::Debug),
        "not raised outside its spans"
    );

    instant(&SEAL);
    drop(span(&WRITE));
    let (inside, other) = mpsc::sync_channel(0);
    let (done, finished) = mpsc::sync_channel(0);
    let other_thread = thread::spawn(move || {
        other.recv().unwrap();
        instant(&SEAL);
        done.send(()).unwrap();
    });
    {
        let _read = span(&READ);
        instant(&SEAL);
        {
            let _write = span(&WRITE);
            instant(&SEAL);
        }
        inside.send(()).unwrap();
        finished.recv().unwrap();
    }
    other_thread.join().unwrap();
    instant(&SEAL);
    drop(span(&WRITE));

    let sink = drained(&mut drain);
    let main = sink.of_callsite(&READ).next().unwrap().id.thread;
    let seals: Vec<_> = sink.of_callsite(&SEAL).map(|m| (m.id.thread, m.depth)).collect();
    assert_eq!(
        seals,
        [(main, 1), (main, 2)],
        "inside the span and its child, on its thread only"
    );
    let writes: Vec<u16> = sink.of_callsite(&WRITE).map(|m| m.depth).collect();
    assert_eq!(writes, [1], "the child span, at debug past info");
    assert_eq!(count(&sink, &READ), 1, "the span itself");
}

#[test]
fn a_span_off_by_the_filter_is_recorded_when_it_opens_a_boost() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    boost(Boost::in_spans(
        "tape.read",
        "eventfull_store".parse().unwrap(),
        LASTING,
    ))
    .unwrap();
    {
        let _read = span(&READ);
        instant(&SEAL);
    }
    instant(&SEAL);
    let sink = drained(&mut drain);
    assert_eq!((count(&sink, &READ), count(&sink, &SEAL)), (1, 1));
    let read = sink.of_callsite(&READ).next().unwrap();
    let seal = sink.of_callsite(&SEAL).next().unwrap();
    assert_eq!((read.depth, seal.depth), (0, 1), "the instant inside the span");
}

#[test]
fn a_boost_that_ends_inside_its_span_ends_there() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    let id = boost(Boost::in_spans(
        "tape.read",
        "eventfull_store".parse().unwrap(),
        LASTING,
    ))
    .unwrap();
    {
        let _read = span(&READ);
        instant(&SEAL);
        end_boost(id, FilterOrigin::Call);
        instant(&SEAL);
        // Its slot taken by a boost of other spans: the open span is not inside it.
        boost(Boost::in_spans(
            "app.frame",
            "eventfull_store".parse().unwrap(),
            LASTING,
        ))
        .unwrap();
        instant(&SEAL);
    }
    let sink = drained(&mut drain);
    assert_eq!(count(&sink, &SEAL), 1, "only before the end");
}

#[test]
fn spans_of_two_boosts_nest() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    boost(Boost::in_spans("app.frame", "ww_tape=debug".parse().unwrap(), LASTING)).unwrap();
    boost(Boost::in_spans(
        "tape.read",
        "eventfull_store".parse().unwrap(),
        LASTING,
    ))
    .unwrap();
    {
        let _frame = span(&FRAME);
        {
            let _read = span(&READ);
            instant(&SEAL);
            drop(span(&WRITE));
        }
        instant(&SEAL);
        drop(span(&WRITE));
    }
    let sink = drained(&mut drain);
    assert_eq!(count(&sink, &SEAL), 1, "only inside the inner span");
    assert_eq!(count(&sink, &WRITE), 2, "inside the outer span, also within the inner");
}

#[test]
fn the_first_drain_hands_the_boosts_in_force() {
    set_filter(Filter::OFF);
    let ended = boost(Boost::everywhere("app".parse().unwrap(), LASTING)).unwrap();
    let kept = boost(Boost::in_spans("tape.read", "ww_tape".parse().unwrap(), LASTING)).unwrap();
    end_boost(ended, FilterOrigin::Call);
    let sink = drained(&mut Drain::new());
    let starts: Vec<_> = sink
        .boosts
        .iter()
        .map(|c| started(c).map(|a| (a.id, a.span.clone())))
        .collect();
    assert_eq!(
        starts,
        [Some((kept, Some("tape.read".into())))],
        "the boost in force, not the one ended"
    );
}

#[test]
fn a_drain_past_the_kept_changes_sees_a_gap() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    drained(&mut drain);
    // One start and one end past the half: two changes more than are kept.
    const ROUNDS: usize = BOOST_CHANGES_MAX / 2 + 1;
    for _ in 0..ROUNDS {
        let id = boost(Boost::everywhere("app".parse().unwrap(), LASTING)).unwrap();
        end_boost(id, FilterOrigin::Call);
    }
    let sink = drained(&mut drain);
    assert_eq!(sink.boosts.len(), BOOST_CHANGES_MAX, "the kept changes");
    assert_eq!(
        sink.boosts.first().map(seq_of),
        Some(3),
        "the oldest two lost: a gap from 1"
    );
    assert!(drained(&mut drain).boosts.is_empty(), "each change once");
}

#[test]
fn a_span_whose_boost_ended_stays_out_of_the_boost_that_took_its_slot() {
    set_filter(Filter::OFF);
    let mut drain = Drain::new();
    let id = boost(Boost::in_spans(
        "app.frame",
        "eventfull_store".parse().unwrap(),
        LASTING,
    ))
    .unwrap();
    {
        let _frame = span(&FRAME);
        end_boost(id, FilterOrigin::Call);
        // The slot is free: the next boost takes it, of other spans.
        boost(Boost::in_spans(
            "tape.read",
            "eventfull_store".parse().unwrap(),
            LASTING,
        ))
        .unwrap();
        {
            let _read = span(&READ);
            instant(&SEAL);
        }
        instant(&SEAL);
    }
    let sink = drained(&mut drain);
    let seals: Vec<u16> = sink.of_callsite(&SEAL).map(|m| m.depth).collect();
    assert_eq!(
        seals,
        [2],
        "inside the new boost's span only, not after it in the outer span"
    );
}

#[test]
fn a_boost_inside_spans_raises_the_boosted_max_level_only() {
    set_filter("info".parse().unwrap());
    assert_eq!(max_level_boosted(), Some(Level::Info), "the filter's alone");
    let id = boost(Boost::in_spans("app.frame", "ww_tape=trace".parse().unwrap(), LASTING)).unwrap();
    assert_eq!(max_level(), Some(Level::Info), "outside the spans, the filter's");
    assert_eq!(max_level_boosted(), Some(Level::Trace), "inside the spans, the boost's");
    assert!(end_boost(id, FilterOrigin::Call), "in force until ended");
    assert_eq!(max_level_boosted(), Some(Level::Info), "the filter's again");
    set_filter(Filter::OFF);
    assert_eq!(max_level_boosted(), None, "nothing selected");
}
