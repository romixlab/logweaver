//! A run whose first pieces are gone: what the pieces left carry, so they decode alone (CAP-22).

use eventfull_core::Tick;
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound};
use exact_units::Millis;
use logweaver::{Settings, Writer};
use logweaver_core::{BoostChangeOwned, FilterChangeOwned};
use logweaver_marks::{Boost, Drain, Filter, Level, boost, event, info, set_filter};
use shrink_wrap::prelude::*;

use crate::common::{Read, finish, options};

/// Pieces the memory bound must drop before the run is read.
const DROPPED_MIN: u64 = 2;
/// Rounds of filler marks at most: far more than [`DROPPED_MIN`] pieces take.
const ROUNDS_MAX: u32 = 2000;

/// Marks a filler with a payload large enough that a few thousand fill a piece.
fn filler(round: u32) {
    let pad = [7_u8; 128];
    info!("filler {round}", round: u64 = u64::from(round), pad: bytes = pad);
}

/// The value in force at the run's end of the state track labelled `label`.
fn in_force(read: &Read, label: &str) -> Vec<u8> {
    let described = read.r.described();
    let def = described.tracks.values().find(|d| d.label == label).unwrap();
    let track = eventfull_store::describe::track_def_id(def);
    let at = read.r.state_at(track, Tick(i64::MAX)).unwrap().unwrap();
    assert!(at.whole, "every put of {label} read");
    at.item.unwrap().payload
}

/// CAP-22: callsites first marked, the filter set and a boost started in the first piece are still known once the
/// memory bound dropped that piece: each piece carries the callsites, the filter and the boosts in force.
#[test]
fn a_run_whose_first_pieces_are_gone_names_its_marks_and_knows_its_filter() {
    set_filter(Filter::up_to(Level::Trace));
    let lasting = Millis::new(10 * 60 * 1000);
    let boosted = boost(Boost::everywhere("store=trace".parse().unwrap(), lasting)).unwrap();
    let run = logweaver_testkit::run::memory_run(
        MemoryBound {
            bytes_max: MEMORY_BYTES_MIN,
        },
        options(),
    )
    .unwrap();
    let mut writer = Writer::new(run, Settings::default()).unwrap();
    let mut drain = Drain::new();
    event!("early");
    drain.drain(&mut writer);

    let dropped = |w: &Writer| w.run().memory_held().unwrap().unwrap().dropped_pieces;
    let rounds = (0..ROUNDS_MAX).take_while(|round| {
        for _ in 0..64 {
            filler(*round);
        }
        drain.drain(&mut writer);
        writer.seal().unwrap();
        dropped(&writer) < DROPPED_MIN
    });
    let rounds = rounds.count();
    assert!(
        dropped(&writer) >= DROPPED_MIN,
        "{rounds} rounds and fewer than {DROPPED_MIN} pieces dropped"
    );
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);

    let defs = read.callsites();
    let names: Vec<&str> = defs.iter().map(|d| d.name.as_str()).collect();
    assert!(
        names.contains(&"early"),
        "the first piece's callsite carried: {names:?}"
    );
    let marks: Vec<u32> = read
        .lanes()
        .into_iter()
        .flat_map(|l| l.items)
        .map(|(_, _, m)| m.callsite.get())
        .collect();
    assert!(!marks.is_empty(), "marks left");
    let early = defs.iter().find(|d| d.name == "early").unwrap().id.get();
    assert!(!marks.contains(&early), "the early mark went with its piece");
    for id in &marks {
        assert!(defs.iter().any(|d| d.id.get() == *id), "mark of callsite {id} named");
    }

    let filter = FilterChangeOwned::from_ww_bytes_owned(&in_force(&read, logweaver::tracks::FILTER_IN_FORCE)).unwrap();
    assert_eq!(filter.filter, "trace", "the filter in force carried");

    let (values, whole) = logweaver_testkit::keyed::values(&read.r, logweaver::tracks::BOOSTS_IN_FORCE).unwrap();
    assert!(whole, "every boost read");
    let boosts: Vec<BoostChangeOwned> = values
        .iter()
        .map(|v| BoostChangeOwned::from_ww_bytes_owned(v).unwrap())
        .collect();
    assert_eq!(boosts.len(), 1, "one boost in force: {boosts:?}");
    let started = boosts
        .first()
        .and_then(|b| match b {
            BoostChangeOwned::Start { seq, filter, .. } => Some((seq.get(), filter.as_str())),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        started,
        (boosted.get(), "store=trace"),
        "the boost started first, with its raise"
    );
}
