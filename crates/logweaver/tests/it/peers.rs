//! PROP-3: round trips to a peer on another host give a map from this host's clock to the peer's, whose bounds hold
//! the peer's clock between the trips.

use eventfull_core::MapItem;
use eventfull_time::{At, ClockKey, Rounding, Tick};
use exact_units::Count;
use logweaver::peers::{RoundTrip, round_trip};
use logweaver::{Settings, host_clock_key};
use logweaver_core::LossOwned;
use logweaver_marks::Drain;
use shrink_wrap::prelude::*;

use crate::common::{finish, memory_writer};

/// The peer's host clock.
const PEER: ClockKey = ClockKey(1 << 63 | 0x5eed);

/// The peer's clock at this host's tick `host`: 2 s behind and 25 parts in a million fast.
fn peer_at(host: i64) -> i64 {
    add(add(host, -2_000_000_000), host.checked_div(40_000).unwrap())
}

fn add(a: i64, b: i64) -> i64 {
    a.checked_add(b).unwrap()
}

/// A trip sent at `sent` that took `out` ns there, `held` ns at the peer and `back` ns back.
fn trip(sent: i64, (out, held, back): (i64, i64, i64)) -> RoundTrip {
    let came = add(sent, out);
    let replied = add(came, held);
    RoundTrip {
        peer: PEER,
        sent: Tick(sent),
        peer_received: Tick(peer_at(came)),
        peer_replied: Tick(peer_at(replied)),
        received: Tick(add(replied, back)),
    }
}

#[test]
fn round_trips_map_the_host_clock_to_the_peer_within_their_bounds() {
    let mut writer = memory_writer(Settings::default());
    let delays = [
        (90_000, 15_000, 110_000),
        (300_000, 20_000, 60_000),
        (70_000, 10_000, 75_000),
    ];
    for (sent, d) in [50_000_000_000, 51_000_000_000, 52_000_000_000].into_iter().zip(delays) {
        round_trip(trip(sent, d));
    }
    let mut back = trip(53_000_000_000, (1, 1, 1));
    back.received = Tick(52_999_999_999);
    round_trip(back);
    Drain::new().drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let read = finish(writer);

    let (track, def) = read
        .tracks()
        .into_iter()
        .find(|(_, d)| {
            let dims = d.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
            eventfull_core::map_track_pair(d.key.get(), dims).is_some_and(|(_, to)| to == PEER)
        })
        .unwrap();
    let dims = def.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
    let pair = eventfull_core::map_track_pair(def.key.get(), dims);
    assert_eq!(
        pair,
        Some((host_clock_key(), PEER)),
        "from this host's clock to the peer's"
    );
    let items: Vec<(Tick, Tick, MapItem)> = read
        .items(track)
        .iter()
        .map(|i| (Tick(i.start), Tick(i.end), MapItem::from_ww_bytes(&i.payload).unwrap()))
        .collect();
    assert_eq!(
        items.len(),
        3,
        "a segment between each two trips, and the last trip's tick"
    );
    let map = eventfull_core::map_of_items(host_clock_key(), PEER, items).unwrap();

    let segments = map.segments();
    let (first, last) = (segments.first().unwrap().a0().0, segments.last().unwrap().a0().0);
    for host in (first..=last).step_by(97_000_000) {
        let at = At {
            clock: host_clock_key(),
            tick: Tick(host),
        };
        let mapped = map.convert(at, Rounding::Floor).unwrap();
        let truth = peer_at(host);
        assert!(
            mapped.at.tick.0.abs_diff(truth) <= mapped.error,
            "at {host}: {mapped:?} against {truth}"
        );
        assert!(mapped.error < 200_000, "about half the longer round trip: {mapped:?}");
    }

    let losses = read.losses();
    assert!(
        losses.contains(&LossOwned::RoundTrips { trips: Count::new(1) }),
        "the trip whose reply came before its request is counted: {losses:?}"
    );
}
