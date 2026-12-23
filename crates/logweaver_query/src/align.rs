//! The clocks of runs read together, aligned on one (PROP-3).
//!
//! A run's lanes are on its host's clock. Runs of one host and boot share it; runs of two hosts meet through maps:
//!
//! - the map track a run keeps to each peer it made round trips to: exact within half a round trip;
//! - the map track each run keeps from its host clock to UTC: within the error of the two hosts' wall clocks.
//!
//! [`Clocks`] reads every map the runs hold and routes a clock to the one asked for along eventfull's clock graph. A
//! route through maps between hosts is taken where one covers the point. Else the route through UTC is. Each point
//! converted carries its error bound.

use std::collections::BTreeMap;
use std::fmt;

use eventfull_core::{MapItem, ProjectState, map_of_items};
use eventfull_store::{ChainReader, ClockGraph, Estimate, MapFault, MapSource, PieceSources, Route, StoreError};
use eventfull_time::{At, ClockKey, Mapped, Rounding, Tick, TickSpan};
use logweaver::UTC_CLOCK;
use shrink_wrap::prelude::*;

/// The routes from the runs' clocks to one clock.
#[derive(Debug)]
pub struct Clocks {
    /// The clock every point is converted to.
    to: ClockKey,
    /// The route from each clock of the runs: through maps between hosts, and through UTC.
    routes: BTreeMap<ClockKey, Routes>,
}

/// The routes from one clock to the target, either of which may be missing.
#[derive(Debug, Default)]
struct Routes {
    hosts: Option<Route>,
    wall: Option<Route>,
}

/// Why a point could not be put on the target clock.
#[derive(Debug)]
pub enum AlignError {
    /// A run's map track could not be read.
    Store(StoreError),
    /// No route through the runs' maps covers the point.
    Unmapped {
        /// The point.
        at: At,
        /// The clock it was to be put on.
        to: ClockKey,
    },
}

impl fmt::Display for AlignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(e) => write!(f, "a map track could not be read: {e}"),
            Self::Unmapped { at, to } => write!(
                f,
                "no map puts tick {} of clock {:x} on clock {:x}",
                at.tick.0, at.clock.0, to.0
            ),
        }
    }
}

impl std::error::Error for AlignError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Unmapped { .. } => None,
        }
    }
}

impl From<StoreError> for AlignError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl Clocks {
    /// The routes from `clocks` to clock `to`, along the maps `chains` hold.
    ///
    /// # Errors
    ///
    /// When a map track could not be read.
    pub fn of_chains<'a, P: PieceSources + Sync + 'a>(
        chains: impl IntoIterator<Item = &'a ChainReader<P>>,
        clocks: impl IntoIterator<Item = ClockKey>,
        to: ClockKey,
    ) -> Result<Self, AlignError> {
        let mut estimates = Vec::new();
        for chain in chains {
            estimates.extend(estimates_of(chain)?);
        }
        Ok(Self::new(estimates, clocks, to))
    }

    /// The routes from `clocks` to clock `to`, along the maps `estimates` give.
    ///
    /// Maps between two hosts' clocks are kept apart from those to UTC: a forest of clocks holds one path between
    /// two clocks, and the path through UTC would hide the closer map between the hosts.
    #[must_use]
    pub fn new(estimates: Vec<Estimate>, clocks: impl IntoIterator<Item = ClockKey>, to: ClockKey) -> Self {
        let (wall, rest): (Vec<_>, Vec<_>) = estimates
            .into_iter()
            .partition(|e| e.from == UTC_CLOCK || e.to == UTC_CLOCK);
        let (peers, defined): (Vec<_>, Vec<_>) = rest
            .into_iter()
            .partition(|e| matches!(e.source, MapSource::Track { .. }));
        let clocks: Vec<ClockKey> = clocks.into_iter().chain([to]).collect();
        let state = ProjectState::default();
        let graph = |estimates: Vec<Estimate>| ClockGraph::build(estimates, &state, clocks.iter().copied());
        let hosts = graph(peers.into_iter().chain(defined.iter().cloned()).collect());
        let wall = graph(defined.into_iter().chain(wall).collect());
        let routes = clocks
            .iter()
            .map(|&from| {
                let routes = Routes {
                    hosts: hosts.route(from, to).ok(),
                    wall: wall.route(from, to).ok(),
                };
                (from, routes)
            })
            .collect();
        Self { to, routes }
    }

    /// The clock points are put on.
    #[must_use]
    pub const fn to(&self) -> ClockKey {
        self.to
    }

    /// `at` on the target clock, rounded to the nearest tick, with its error bound in ticks of the target clock.
    ///
    /// # Errors
    ///
    /// When no route covers `at`: its clock has no maps to the target, or they end before or start after it.
    pub fn align(&self, at: At) -> Result<Mapped, AlignError> {
        if at.clock == self.to {
            return Ok(Mapped { at, error: 0 });
        }
        let unmapped = AlignError::Unmapped { at, to: self.to };
        let routes = self.routes.get(&at.clock).ok_or(unmapped)?;
        [&routes.hosts, &routes.wall]
            .into_iter()
            .flatten()
            .find_map(|r| r.map.convert(at, Rounding::NearestEven).ok())
            .ok_or(AlignError::Unmapped { at, to: self.to })
    }

    /// The stretches of `clock` that may land in `target`, a span of the target clock: by start, without overlap.
    ///
    /// They are rounded outward and taken over every route, so a read of them misses no point, and [`Clocks::align`]
    /// decides on each point read. A wall clock that was set back lands two stretches on the same ticks. `None`
    /// without a route.
    #[must_use]
    pub fn sources(&self, clock: ClockKey, target: TickSpan) -> Option<Vec<TickSpan>> {
        if clock == self.to {
            return Some(vec![target]);
        }
        let routes = self.routes.get(&clock)?;
        if routes.hosts.is_none() && routes.wall.is_none() {
            return None;
        }
        let mut found: Vec<TickSpan> = [&routes.hosts, &routes.wall]
            .into_iter()
            .flatten()
            .flat_map(|route| route.map.pieces(target))
            .map(|piece| piece.source)
            .collect();
        found.sort_by_key(|span| (span.start(), span.end()));
        let mut apart: Vec<TickSpan> = Vec::with_capacity(found.len());
        for span in found {
            match apart.last_mut() {
                Some(last) if span.start() <= last.end() => {
                    let end = last.end().max(span.end());
                    *last = TickSpan::new(last.start(), end).unwrap_or(*last);
                }
                _ => apart.push(span),
            }
        }
        Some(apart)
    }
}

/// The maps of `chain`: those of its definitions and those of its map tracks.
fn estimates_of<P: PieceSources + Sync>(chain: &ChainReader<P>) -> Result<Vec<Estimate>, StoreError> {
    let described = chain.described();
    let run = described.id;
    // a run's id ranks its maps among others' of the same pair; one with none gives no estimate of its own
    let mut estimates: Vec<Estimate> = run
        .iter()
        .flat_map(|&run| {
            described.maps.values().map(move |map| Estimate {
                map: Ok(map.clone()),
                from: map.from(),
                to: map.to(),
                source: MapSource::Described { run },
            })
        })
        .collect();
    for (track, def) in chain.tracks() {
        let Some(def) = def else {
            continue;
        };
        let dimensions = def.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
        let Some((from, to)) = eventfull_core::map_track_pair(def.key.get(), dimensions) else {
            continue;
        };
        let reads = chain.event_reads(track)?;
        let mut items = Vec::new();
        let mut fault = None;
        for item in reads.iter_items(reads.lower_bound(i64::MIN)?..reads.end_ordinal()) {
            let item = item?;
            match MapItem::from_ww_bytes(&item.payload) {
                Ok(map) => items.push((Tick(item.start), Tick(item.end), map)),
                Err(why) => {
                    fault.get_or_insert(MapFault::Payload {
                        start: Tick(item.start),
                        why,
                    });
                }
            }
        }
        let map = match fault {
            Some(fault) => Err(fault),
            None => map_of_items(from, to, items).map_err(MapFault::Map),
        };
        let runs = run.into_iter().collect();
        estimates.push(Estimate {
            map,
            from,
            to,
            source: MapSource::Track { track, runs },
        });
    }
    Ok(estimates)
}

#[cfg(test)]
mod tests {
    use eventfull_core::TrackId;
    use eventfull_time::{ClockMap, MapSegment, Ratio64};

    use super::*;

    const HOME: ClockKey = ClockKey(0x10);
    const NODE: ClockKey = ClockKey(0x20);
    const LOST: ClockKey = ClockKey(0x30);

    /// A map from `from` to `to` over `segments`, as a run's map track gives it.
    fn track(from: ClockKey, to: ClockKey, segments: Vec<MapSegment>) -> Estimate {
        Estimate {
            map: Ok(ClockMap::new(from, to, segments).unwrap()),
            from,
            to,
            source: MapSource::Track {
                track: TrackId(from.0 ^ to.0),
                runs: Vec::new(),
            },
        }
    }

    /// Wall clocks: the home's UTC is its tick plus 1000, the node's its tick plus 3000, each within 50 ticks.
    /// Between ticks 100 and 200 of the home the node's peer map holds it 2000 ahead, within 5 ticks.
    fn clocks() -> Clocks {
        let wall = |from, b0| {
            let segment = MapSegment::new(Tick(0), None, Tick(b0), Ratio64::ONE, 50).unwrap();
            track(from, UTC_CLOCK, vec![segment])
        };
        let peer = MapSegment::new(Tick(100), Some(Tick(200)), Tick(2100), Ratio64::ONE, 5).unwrap();
        let estimates = vec![wall(HOME, 1000), wall(NODE, 3000), track(HOME, NODE, vec![peer])];
        Clocks::new(estimates, [HOME, NODE, LOST], HOME)
    }

    #[test]
    fn a_point_on_the_target_clock_stays_exact() {
        let at = At::new(HOME, Tick(7));
        assert_eq!(clocks().align(at).unwrap(), Mapped { at, error: 0 });
    }

    #[test]
    fn the_map_between_hosts_is_taken_where_it_covers_the_point() {
        let mapped = clocks().align(At::new(NODE, Tick(2150))).unwrap();
        assert_eq!((mapped.at, mapped.error), (At::new(HOME, Tick(150)), 5));
    }

    #[test]
    fn the_wall_clocks_carry_a_point_the_map_between_hosts_does_not_cover() {
        let mapped = clocks().align(At::new(NODE, Tick(10))).unwrap();
        assert_eq!(mapped.at, At::new(HOME, Tick(2010)), "UTC 3010 is the home's 2010");
        assert_eq!(mapped.error, 100, "the two wall clocks' errors add up");
    }

    fn span(start: i64, end: i64) -> TickSpan {
        TickSpan::new(Tick(start), Tick(end)).unwrap()
    }

    #[test]
    fn the_way_back_covers_every_route_without_overlap() {
        // The peer map lands node ticks 2140 to 2160 in the span, the wall clocks 0 to 0: before the node's map
        assert_eq!(clocks().sources(NODE, span(140, 160)), Some(vec![span(2140, 2160)]));
        // Past the peer map the wall clocks alone answer: home 2010 is node 10
        assert_eq!(clocks().sources(NODE, span(2010, 2020)), Some(vec![span(10, 20)]));
        assert_eq!(clocks().sources(HOME, span(1, 2)), Some(vec![span(1, 2)]));
        assert_eq!(clocks().sources(LOST, span(1, 2)), None, "no map leads there");
    }

    #[test]
    fn a_wall_clock_set_back_gives_both_stretches() {
        let on = |a0, a1, b0| MapSegment::new(Tick(a0), a1, Tick(b0), Ratio64::ONE, 50).unwrap();
        // At home tick 100 the wall clock went back by 60
        let map = ClockMap::one_way(HOME, UTC_CLOCK, vec![on(0, Some(Tick(100)), 1000), on(100, None, 1040)]);
        let estimate = Estimate {
            map: Ok(map.unwrap()),
            ..track(HOME, UTC_CLOCK, vec![on(0, None, 0)])
        };
        let clocks = Clocks::new(vec![estimate], [HOME], UTC_CLOCK);
        let stretches = clocks.sources(HOME, span(1050, 1060)).unwrap();
        assert_eq!(stretches, [span(50, 60), span(110, 120)]);
    }

    #[test]
    fn a_clock_without_maps_is_unmapped() {
        let at = At::new(LOST, Tick(1));
        assert!(matches!(clocks().align(at), Err(AlignError::Unmapped { to: HOME, .. })));
    }
}
