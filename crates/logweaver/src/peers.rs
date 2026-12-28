//! Round trips to peers on other hosts, and the maps from this host's clock to theirs that the writer keeps of them
//! (PROP-3).
//!
//! A request to a peer and its reply give four readings of two clocks. This host's clock is read when the request
//! leaves (t1) and when the reply comes (t4). The peer's host clock is read when the request comes (t2) and when the
//! reply leaves (t3). At the trip's middle on this host's clock, (t1 + t4) / 2, the peer's clock reads
//! (t2 + t3) / 2. That holds within half the round trip less the peer's time, ((t4 − t1) − (t3 − t2)) / 2, however
//! the trip was split between its two ways. A lease beat gives these readings each time it is answered.
//!
//! [`round_trip`] hands a trip to the writer through a queue of [`ROUND_TRIPS_MAX`]. The writer keeps a map track
//! from this host's clock ([`crate::host_clock_key`]) to each peer's, up to [`PEERS_MAX`] peers. It writes a segment
//! between each two trips in a row, through their middles, with the larger of their error bounds. The bound holds
//! while the clocks' rates stay the same between the two trips, as a crystal's do over seconds. The last trip holds
//! at its middle alone: it is written there when the writer finishes. A trip the writer does not write is counted in
//! the run ([`logweaver_core::Loss::RoundTrips`]).
//!
//! ```
//! use logweaver::peers::{RoundTrip, round_trip};
//! use eventfull_time::{ClockKey, Tick};
//!
//! # let peer = ClockKey(1 << 63 | 7);
//! let sent = logweaver::host_tick();
//! // the request goes out; the reply carries the peer's readings and its clock's key
//! # let (peer_received, peer_replied) = (Tick(5_000), Tick(5_100));
//! let received = logweaver::host_tick();
//! round_trip(RoundTrip { peer, sent, peer_received, peer_replied, received });
//! ```

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Mutex, MutexGuard, PoisonError};

use eventfull_store::{EventsWriter, RunWriter};
use eventfull_time::{ClockKey, MapSegment, Ratio64, Tick};
use exact_units::{Count, Nanos, units};
use shrink_wrap::prelude::*;

use crate::WriteError;
use crate::clock::host_clock_key;

/// Round trips the queue to the writer holds at most: a trip that finds it full is lost and counted.
pub const ROUND_TRIPS_MAX: Count<units::Event, u16> = Count::new(256);

/// Peers a run keeps maps to at most: a trip to one more is lost and counted.
pub const PEERS_MAX: Count<units::Item, u8> = Count::new(64);

/// The readings of one round trip to a peer: two of this host's clock and two of the peer's host clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoundTrip {
    /// The peer's host clock: its [`crate::host_clock_key`], which its reply carries.
    pub peer: ClockKey,
    /// This host's clock when the request left ([`crate::host_tick`]).
    pub sent: Tick,
    /// The peer's clock when the request came.
    pub peer_received: Tick,
    /// The peer's clock when the reply left.
    pub peer_replied: Tick,
    /// This host's clock when the reply came.
    pub received: Tick,
}

/// Where a peer's clock stood at one tick of this host's clock, within an error bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeerReading {
    /// The tick of this host's clock: the middle of the trip.
    pub host: Tick,
    /// The peer's clock then.
    pub peer: Tick,
    /// How far the peer's clock may lie from [`Self::peer`]: half the round trip less the peer's time, and a tick
    /// for each middle's rounding.
    pub error: Nanos<u64>,
}

impl RoundTrip {
    /// What the trip tells of the peer's clock; `None` when its readings go back or the peer held it longer than
    /// the trip took.
    #[must_use]
    pub fn reading(&self) -> Option<PeerReading> {
        let (t1, t2, t3, t4) = (self.sent.0, self.peer_received.0, self.peer_replied.0, self.received.0);
        let trip = t4.checked_sub(t1).filter(|d| *d >= 0)?;
        let held = t3.checked_sub(t2).filter(|d| (0..=trip).contains(d))?;
        let spread = trip.checked_sub(held)?.unsigned_abs();
        Some(PeerReading {
            host: Tick(t1.checked_add(trip / 2)?),
            peer: Tick(t2.checked_add(held / 2)?),
            error: Nanos::new(spread.div_ceil(2).checked_add(1)?),
        })
    }
}

impl PeerReading {
    /// The segment from this reading to `next`, through both: the peer's clock between them within the larger of
    /// their bounds, and a tick for the slope's rounding. `None` when `next` is not later on both clocks.
    #[must_use]
    pub fn segment_to(&self, next: &Self) -> Option<MapSegment> {
        let host = next.host.0.checked_sub(self.host.0).filter(|d| *d > 0)?;
        let peer = next.peer.0.checked_sub(self.peer.0).filter(|d| *d > 0)?;
        let slope = Ratio64::new(peer.unsigned_abs(), host.unsigned_abs())?;
        let error = self.error.get().max(next.error.get()).checked_add(1)?;
        MapSegment::new(self.host, Some(next.host), self.peer, slope, error)
    }

    /// The segment that holds at this reading's tick alone.
    fn point(&self) -> Option<MapSegment> {
        let end = self.host.0.checked_add(1)?;
        MapSegment::new(self.host, Some(Tick(end)), self.peer, Ratio64::ONE, self.error.get())
    }
}

/// The round trips handed on and not taken yet, and those the queue had no room for.
struct Queue {
    trips: VecDeque<RoundTrip>,
    lost: u64,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    trips: VecDeque::new(),
    lost: 0,
});

fn queue() -> MutexGuard<'static, Queue> {
    // a holder that panicked left the queue whole: each change is a push, a pop or an add
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Hands `trip` to the writer, which maps this host's clock to the peer's from it.
///
/// It never waits on the writer: a trip that finds [`ROUND_TRIPS_MAX`] waiting is lost and counted.
pub fn round_trip(trip: RoundTrip) {
    let mut queue = queue();
    if queue.trips.len() < usize::from(ROUND_TRIPS_MAX.get()) {
        queue.trips.push_back(trip);
    } else {
        queue.lost = queue.lost.saturating_add(1);
    }
}

/// The writer's maps to peers.
#[derive(Default)]
pub(crate) struct Peers {
    maps: BTreeMap<u64, PeerMap>,
    /// Trips this writer took and did not write.
    lost: u64,
}

/// A map track to one peer, and the last reading written into it.
struct PeerMap {
    track: EventsWriter,
    last: PeerReading,
}

impl Peers {
    /// Takes the trips waiting and writes their segments into `run`, whose host clock is numbered `host`.
    pub(crate) fn write(&mut self, run: &mut RunWriter, host: u32) -> Result<(), WriteError> {
        let trips: Vec<RoundTrip> = queue().trips.drain(..).collect();
        for trip in trips {
            if !self.write_trip(run, host, &trip)? {
                self.lost = self.lost.saturating_add(1);
            }
        }
        Ok(())
    }

    /// Writes `trip`; false when it is lost.
    fn write_trip(&mut self, run: &mut RunWriter, host: u32, trip: &RoundTrip) -> Result<bool, WriteError> {
        let Some(reading) = trip.reading() else {
            return Ok(false);
        };
        if let Some(map) = self.maps.get_mut(&trip.peer.0) {
            let Some(segment) = map.last.segment_to(&reading) else {
                return Ok(false);
            };
            push(&mut map.track, &segment)?;
            map.last = reading;
            return Ok(true);
        }
        let own = host_clock_key();
        if trip.peer == own || self.maps.len() >= usize::from(PEERS_MAX.get()) {
            return Ok(false);
        }
        let number = run.next_track_number()?;
        let def = eventfull_store::map_track_def(number, host, own, trip.peer);
        let track = run.add_events_track(&def)?;
        self.maps.insert(trip.peer.0, PeerMap { track, last: reading });
        Ok(true)
    }

    /// Writes each map's last reading, which no later one closes, as the segment of its tick.
    pub(crate) fn finish(&mut self) -> Result<(), WriteError> {
        for map in self.maps.values_mut() {
            let segment = map.last.point().ok_or(WriteError::Broken)?;
            push(&mut map.track, &segment)?;
        }
        Ok(())
    }

    /// Seals every map track.
    pub(crate) fn seal(&mut self) -> Result<(), WriteError> {
        for map in self.maps.values_mut() {
            map.track.seal()?;
        }
        Ok(())
    }

    /// Trips lost since the process started: those the queue had no room for, and those this writer took and did
    /// not write.
    pub(crate) fn lost(&self) -> Count<units::Event, u64> {
        Count::new(queue().lost.saturating_add(self.lost))
    }
}

/// Appends `segment` to the map track `track`.
fn push(track: &mut EventsWriter, segment: &MapSegment) -> Result<(), WriteError> {
    let (start, end, item) = eventfull_core::MapItem::of_segment(segment, false);
    track.push(start, end, 0, &item.to_ww_bytes_owned()?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two hosts' clocks: the peer's runs `ppm` parts in a million fast and stands `offset` ns ahead at 0.
    struct Hosts {
        offset: i64,
        ppm: i64,
    }

    impl Hosts {
        fn peer(&self, host: i64) -> i64 {
            let drift = host.checked_mul(self.ppm).unwrap().checked_div(1_000_000).unwrap();
            add(add(host, self.offset), drift)
        }

        /// A trip sent at `sent`, `out` ns on the way there, held `held` ns, `back` ns on the way back.
        fn trip(&self, sent: i64, (out, held, back): (i64, i64, i64)) -> RoundTrip {
            let came = add(sent, out);
            let replied = add(came, held);
            RoundTrip {
                peer: ClockKey(1 << 63 | 9),
                sent: Tick(sent),
                peer_received: Tick(self.peer(came)),
                peer_replied: Tick(self.peer(replied)),
                received: Tick(add(replied, back)),
            }
        }
    }

    fn add(a: i64, b: i64) -> i64 {
        a.checked_add(b).unwrap()
    }

    /// Whether `got` lies within `bound` of `truth`.
    fn within(got: Tick, truth: i64, bound: u64) -> bool {
        got.0.abs_diff(truth) <= bound
    }

    #[test]
    fn a_trip_bounds_the_peer_clock_by_half_its_round_trip() {
        let hosts = Hosts {
            offset: 7_000_000_000,
            ppm: 0,
        };
        // 300 µs out, 50 µs held, 100 µs back: the middle is 100 µs off the even split
        let trip = hosts.trip(1_000_000, (300_000, 50_000, 100_000));
        let r = trip.reading().unwrap();
        assert_eq!(r.host, Tick(1_225_000), "the middle of the trip");
        assert_eq!(r.error.get(), 200_001, "half of 450 µs less 50 µs held, and a tick");
        let truth = hosts.peer(r.host.0);
        assert!(within(r.peer, truth, r.error.get()), "{r:?} against {truth}");
    }

    #[test]
    fn readings_that_go_back_are_refused() {
        let hosts = Hosts { offset: 0, ppm: 0 };
        let mut trip = hosts.trip(1_000, (10, 5, 10));
        trip.received = Tick(999);
        assert_eq!(trip.reading(), None, "the reply before the request");
        let mut trip = hosts.trip(1_000, (10, 5, 10));
        trip.peer_replied = Tick(add(trip.peer_received.0, 100));
        assert_eq!(trip.reading(), None, "held longer than the trip");
    }

    #[test]
    fn a_segment_between_two_trips_holds_the_drifting_peer_clock_within_its_bound() {
        let hosts = Hosts {
            offset: -3_000_000_000,
            ppm: 40,
        };
        let a = hosts.trip(10_000_000_000, (80_000, 20_000, 120_000)).reading().unwrap();
        let b = hosts.trip(11_000_000_000, (150_000, 30_000, 40_000)).reading().unwrap();
        let s = a.segment_to(&b).unwrap();
        let larger = a.error.max(b.error).get();
        assert_eq!(
            s.error(),
            larger.checked_add(1).unwrap(),
            "the larger bound and the slope's tick"
        );
        for host in (a.host.0..b.host.0).step_by(50_000_000) {
            let got = s.map(Tick(host), eventfull_time::Rounding::Floor).unwrap();
            let truth = hosts.peer(host);
            assert!(within(got, truth, s.error()), "at {host}: {got:?} against {truth}");
        }
        assert_eq!(b.segment_to(&a), None, "not later");
    }
}
