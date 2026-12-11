//! What a reader sees of the level boosts: each start with its raise, spans and lasting, each end and why.

use exact_units::{Millis, Nanos};
use logweaver::Settings;
use logweaver_core::{BoostChangeOwned, BoostEnd, FilterOrigin};
use logweaver_marks::{
    Boost, Drain, Filter, FilterOrigin as MarksOrigin, boost, boost_from, boosts, end_boost, end_boosts_due, set_filter,
};
use shrink_wrap::prelude::*;

use crate::common::{finish, memory_writer};

/// Long enough that no drain's clock reaches a boost's end during the test.
const LASTING: Millis<u64> = Millis::new(10 * 60 * 1000);

#[test]
fn each_start_and_end_of_a_boost_is_an_item_of_the_run() {
    set_filter(Filter::OFF);
    let before = boost(Boost::in_spans("tape.read", "ww_tape=trace".parse().unwrap(), LASTING)).unwrap();
    let mut writer = memory_writer(Settings::default());
    let mut drain = Drain::new();
    drain.drain(&mut writer);
    let remote = boost_from(
        Boost::everywhere("store=debug".parse().unwrap(), LASTING),
        MarksOrigin::Remote,
    )
    .unwrap();
    let until = boosts().last().unwrap().until;
    end_boost(before, MarksOrigin::Call);
    end_boosts_due(until);
    drain.drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());

    let items = finish(writer).labelled(logweaver::tracks::BOOSTS);
    let changes: Vec<BoostChangeOwned> = items
        .iter()
        .map(|i| BoostChangeOwned::from_ww_bytes_owned(&i.payload).unwrap())
        .collect();
    let lasting = Nanos::new(LASTING.get() * 1_000_000);
    let want = [
        BoostChangeOwned::Start {
            seq: exact_units::Seq::new(before.get()),
            filter: "ww_tape=trace".to_owned(),
            span: "tape.read".to_owned(),
            lasting,
            origin: FilterOrigin::Call,
        },
        BoostChangeOwned::Start {
            seq: exact_units::Seq::new(remote.get()),
            filter: "store=debug".to_owned(),
            span: String::new(),
            lasting,
            origin: FilterOrigin::Remote,
        },
        BoostChangeOwned::End {
            seq: exact_units::Seq::new(remote.get() + 1),
            boost: exact_units::Seq::new(before.get()),
            why: BoostEnd::Ended {
                origin: FilterOrigin::Call,
            },
        },
        BoostChangeOwned::End {
            seq: exact_units::Seq::new(remote.get() + 2),
            boost: exact_units::Seq::new(remote.get()),
            why: BoostEnd::Lapsed,
        },
    ];
    assert_eq!(
        changes, want,
        "the boost in force at the first drain, then each start and end"
    );
    let starts: Vec<i64> = items.iter().map(|i| i.start).collect();
    assert!(starts.is_sorted(), "at the times they took effect: {starts:?}");
    assert_eq!(
        items.last().map(|i| i.start),
        i64::try_from(until.get()).ok(),
        "lapsed at its end"
    );
}
