//! The run's clocks: the host's monotonic clock, which every track is on, and the marks' clock with its map to it.
//!
//! The marks stamp nanoseconds since [`logweaver_marks::epoch`]. The writer reads where that epoch lies on the host
//! clock once, between two readings of the host clock, and adds the offset to every record's times. The run keeps
//! the marks' clock and the map with its error bound, so a reader knows how exact the conversion is. The writer's
//! own tracks, the callsites and the losses, are on the marks' clock: a store writes a clock and its map only before
//! data on it.
//!
//! The run also keeps a map track from the host clock to UTC ([`UTC_CLOCK`]): a segment read at the writer's start,
//! from the marks' epoch on, so a reader dates the run's records. A wall clock step shows as a new segment. No track
//! is on UTC, so the run names it by its key alone.

use eventfull_time::{Clock, ClockError, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick};
use exact_units::Magnitude;
use exact_units::Nanos;

use crate::WriteError;

/// The host clock's key: the one eventfull's live data and sample runs use, so the run lines up with them unmapped.
pub const HOST_CLOCK: ClockKey = ClockKey(0x4057);

/// The marks' clock's key: nanoseconds since [`logweaver_marks::epoch`].
pub const MARKS_CLOCK: ClockKey = ClockKey(0x4c57);

/// The key of UTC, nanoseconds since the Unix epoch: the target of the run's map track from the host clock.
pub const UTC_CLOCK: ClockKey = ClockKey(0x5554);

/// The host clock: 1 GHz from boot, one tick its resolution. A tick is a nanosecond of `CLOCK_MONOTONIC`, the
/// clock `std::time::Instant` reads on Linux.
pub(crate) fn host_clock() -> Result<Clock, ClockError> {
    Clock::with_tick_resolution(
        HOST_CLOCK,
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".to_owned(),
    )
}

/// The marks' clock: 1 GHz from the marks' epoch.
pub(crate) fn marks_clock() -> Result<Clock, ClockError> {
    Clock::with_tick_resolution(
        MARKS_CLOCK,
        ClockOrigin::Free,
        Rate::new(Magnitude::pow10(9)),
        "logweaver marks".to_owned(),
    )
}

/// Where the marks' epoch lies on the host clock, within an error bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Epoch {
    /// The host tick of the marks' time 0.
    pub(crate) host: i64,
    /// How far the true host tick may lie from [`Self::host`], in ns.
    pub(crate) error: Nanos<u64>,
}

impl Epoch {
    /// The marks' epoch on the host clock, read between two readings of it.
    pub(crate) fn read() -> Result<Self, WriteError> {
        let before = host_now();
        let marks = logweaver_marks::now();
        let after = host_now();
        Self::between(before, marks, after)
    }

    /// The epoch from a marks reading `marks` taken between host readings `before` and `after`: their middle, within
    /// half their distance.
    pub(crate) fn between(before: i64, marks: Nanos<u64>, after: i64) -> Result<Self, WriteError> {
        let out = || WriteError::Time { at: marks };
        let width = after.checked_sub(before).filter(|w| *w >= 0).ok_or_else(out)?;
        let middle = before.checked_add(width / 2).ok_or_else(out)?;
        let marks = i64::try_from(marks.get()).ok().ok_or_else(out)?;
        Ok(Self {
            host: middle.checked_sub(marks).ok_or_else(out)?,
            error: Nanos::new(width.unsigned_abs().div_ceil(2)),
        })
    }

    /// The host tick of marks time `at`.
    pub(crate) fn tick(self, at: Nanos<u64>) -> Result<Tick, WriteError> {
        i64::try_from(at.get())
            .ok()
            .and_then(|ns| self.host.checked_add(ns))
            .map(Tick)
            .ok_or(WriteError::Time { at })
    }

    /// The tick of the marks' clock now.
    pub(crate) fn marks_now() -> Result<Tick, WriteError> {
        let now = logweaver_marks::now();
        i64::try_from(now.get())
            .ok()
            .map(Tick)
            .ok_or(WriteError::Time { at: now })
    }

    /// The map from the marks' clock to the host clock: this offset from marks time 0 on, within the error bound.
    pub(crate) fn map(self) -> Result<ClockMap, WriteError> {
        let segment = MapSegment::new(Tick(0), None, Tick(self.host), Ratio64::ONE, self.error.get())
            .ok_or(WriteError::Time { at: Nanos::new(0) })?;
        ClockMap::new(MARKS_CLOCK, HOST_CLOCK, vec![segment]).map_err(WriteError::Map)
    }
}

/// The wall clock read between two readings of the host clock: where a host tick lies in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Wall {
    /// The host tick of the reading: the middle of the two host readings.
    pub(crate) host: i64,
    /// The UTC tick read, in ns since the Unix epoch.
    pub(crate) utc: i64,
    /// How far the true host tick of the reading may lie from [`Self::host`], in ns.
    pub(crate) error: Nanos<u64>,
}

impl Wall {
    /// The system's wall clock, read between two readings of the host clock.
    pub(crate) fn read() -> Result<Self, WriteError> {
        let before = host_now();
        let wall = std::time::SystemTime::now();
        let after = host_now();
        // before the Unix epoch, or past the range of a UTC tick
        let utc = wall
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|since| i64::try_from(since.as_nanos()).ok())
            .ok_or(WriteError::WallTime)?;
        Self::between(before, utc, after)
    }

    /// The reading of UTC tick `utc` taken between host readings `before` and `after`: their middle, within half
    /// their distance.
    pub(crate) fn between(before: i64, utc: i64, after: i64) -> Result<Self, WriteError> {
        let width = after
            .checked_sub(before)
            .filter(|w| *w >= 0)
            .ok_or(WriteError::WallTime)?;
        Ok(Self {
            host: before.checked_add(width / 2).ok_or(WriteError::WallTime)?,
            utc,
            error: Nanos::new(width.unsigned_abs().div_ceil(2)),
        })
    }

    /// The segment of the map from the host clock to UTC that this reading gives from host tick `from` on, at a
    /// rate of 1: `from` may lie before the reading, as far as the host clock and the wall clock ran together.
    pub(crate) fn segment(self, from: i64) -> Result<MapSegment, WriteError> {
        let utc = from
            .checked_sub(self.host)
            .and_then(|d| self.utc.checked_add(d))
            .ok_or(WriteError::WallTime)?;
        MapSegment::new(Tick(from), None, Tick(utc), Ratio64::ONE, self.error.get()).ok_or(WriteError::WallTime)
    }
}

/// The host clock's tick now.
#[cfg(unix)]
pub(crate) fn host_now() -> i64 {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    t.tv_sec.saturating_mul(1_000_000_000).saturating_add(t.tv_nsec)
}

/// The host clock's tick now: off Unix the marks' own time, so the epoch is at host tick 0.
#[cfg(not(unix))]
pub(crate) fn host_now() -> i64 {
    i64::try_from(logweaver_marks::now().get()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_epoch_is_the_middle_of_its_readings() {
        let e = Epoch::between(1_000, Nanos::new(300), 1_011).unwrap();
        assert_eq!(e.host, 1_005 - 300, "the middle, less the marks' time");
        assert_eq!(e.error.get(), 6, "half the width, rounded up");
        assert_eq!(
            e.tick(Nanos::new(10)).unwrap(),
            Tick(715),
            "a marks time on the host clock"
        );
    }

    #[test]
    fn readings_out_of_order_or_range_are_refused() {
        assert!(
            Epoch::between(10, Nanos::new(0), 5).is_err(),
            "the host clock went back"
        );
        assert!(Epoch::between(0, Nanos::new(u64::MAX), 1).is_err(), "past i64");
        let e = Epoch::between(i64::MAX - 1, Nanos::new(0), i64::MAX).unwrap();
        assert!(e.tick(Nanos::new(5)).is_err(), "a time past the host clock's range");
    }

    #[test]
    fn the_map_carries_the_error_bound() {
        let e = Epoch::between(100, Nanos::new(20), 104).unwrap();
        let map = e.map().unwrap();
        assert_eq!(map.from(), MARKS_CLOCK, "from the marks' clock");
        assert_eq!(map.to(), HOST_CLOCK, "to the host clock");
    }

    #[test]
    fn a_wall_reading_maps_host_ticks_to_utc_at_rate_one() {
        let w = Wall::between(1_000, 1_765_000_000_000_000_000, 1_011).unwrap();
        assert_eq!(w.host, 1_005, "the middle of the host readings");
        assert_eq!(w.error.get(), 6, "half the width, rounded up");
        let s = w.segment(205).unwrap();
        assert_eq!(s.a0(), Tick(205), "from the given host tick");
        assert_eq!(
            s.b0(),
            Tick(1_765_000_000_000_000_000 - 800),
            "UTC there, 800 ns before the reading"
        );
        assert!(Wall::between(10, 0, 5).is_err(), "the host clock went back");
        assert!(w.segment(i64::MIN).is_err(), "a host tick too far before the reading");
    }

    #[test]
    fn a_real_reading_puts_marks_times_between_host_readings() {
        let e = Epoch::read().unwrap();
        let before = host_now();
        let marks = e.tick(logweaver_marks::now()).unwrap();
        let after = host_now();
        let error = i64::try_from(e.error.get()).unwrap();
        assert!(before - error <= marks.0, "{before} - {error} <= {marks:?}");
        assert!(marks.0 <= after + error, "{marks:?} <= {after} + {error}");
    }
}
