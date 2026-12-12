//! The marks' filter, budgets and boosts decide which records are kept; `log`'s maximum level follows them.

use exact_units::{Bytes, Millis};
use log::LevelFilter;
use logweaver_marks::{Boost, BoostId, Filter, FilterOrigin, Level, boost, end_boost, set_filter, set_target_budget};

use crate::{drained, install, with_message};

/// Long enough that no drain's clock reaches a boost's end during a test.
const LASTING: Millis<u64> = Millis::new(10 * 60 * 1000);

#[test]
fn the_maximum_level_follows_the_filter() {
    set_filter(Filter::OFF);
    install();
    assert_eq!(log::max_level(), LevelFilter::Off, "nothing selected");
    set_filter("warn,net=debug".parse().unwrap());
    assert_eq!(log::max_level(), LevelFilter::Debug, "the finest target's level");
    set_filter(Filter::up_to(Level::Error));
    assert_eq!(log::max_level(), LevelFilter::Error, "lowered again");
    assert!(log::log_enabled!(log::Level::Error));
    assert!(!log::log_enabled!(log::Level::Warn));
}

#[test]
fn a_target_keeps_the_records_its_level_selects() {
    install();
    set_filter("warn,net=debug".parse().unwrap());
    log::debug!(target: "net", "net debug");
    log::trace!(target: "net", "net trace");
    log::debug!(target: "disk", "disk debug");
    log::warn!(target: "disk", "disk warn");
    let sink = drained();
    let kept = |m: &str| with_message(&sink, m).len();
    assert_eq!(
        [
            kept("net debug"),
            kept("net trace"),
            kept("disk debug"),
            kept("disk warn")
        ],
        [1, 0, 0, 1],
        "{:?}",
        sink.marks
    );
}

#[test]
fn a_boost_raises_the_maximum_level_while_it_lasts() {
    install();
    set_filter(Filter::up_to(Level::Info));
    assert_eq!(log::max_level(), LevelFilter::Info);
    let id: BoostId = boost(Boost::in_spans("outer", Filter::up_to(Level::Debug), LASTING)).unwrap();
    assert_eq!(log::max_level(), LevelFilter::Debug, "raised for the boost's spans");
    {
        let _outer = logweaver_marks::span!("outer");
        log::debug!("inside");
    }
    log::debug!("outside");
    assert!(end_boost(id, FilterOrigin::Call));
    assert_eq!(log::max_level(), LevelFilter::Info, "back at the boost's end");
    let sink = drained();
    let kept = |m: &str| with_message(&sink, m).len();
    assert_eq!((kept("inside"), kept("outside")), (1, 0), "kept only inside its spans");
}

#[test]
fn a_flooding_target_is_held_to_its_budget() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(Some(Bytes::new(4 << 10)));
    for _ in 0..10_000 {
        log::info!(target: "flood", "flood");
    }
    log::info!(target: "quiet", "quiet");
    let sink = drained();
    assert_eq!(with_message(&sink, "quiet").len(), 1, "the quiet target is whole");
    let kept = with_message(&sink, "flood").len();
    assert!(kept < 10_000, "the flood lost records: {kept} kept");
    let over = sink.over_budget.iter().find(|o| o.target == "flood");
    let over = over.unwrap();
    assert_eq!(
        over.dropped.get(),
        10_000 - u64::try_from(kept).unwrap(),
        "each one counted"
    );
}
