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
//!
//! The host clock's key names the host and its boot ([`host_clock_key`]): the runs of one boot share the clock, and
//! those of two hosts have two clocks, which round trips between them map ([`crate::peers`]).

use std::sync::OnceLock;

use eventfull_time::{Clock, ClockError, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick};
use exact_units::Magnitude;
use exact_units::Nanos;

use crate::WriteError;

/// The host clock's key where the host's boot cannot be named ([`host_clock_key`]): the one eventfull's live data
/// and sample runs use.
pub const HOST_CLOCK: ClockKey = ClockKey(0x4057);

/// Where Linux, Android's too, keeps the id of the boot: a UUID, new at each boot.
#[cfg(any(target_os = "linux", target_os = "android"))]
const BOOT_ID_PATH: &str = "/proc/sys/kernel/random/boot_id";

/// The marks' clock's key: nanoseconds since [`logweaver_marks::epoch`].
pub const MARKS_CLOCK: ClockKey = ClockKey(0x4c57);

/// The key of UTC, nanoseconds since the Unix epoch: the target of the run's map track from the host clock.
pub const UTC_CLOCK: ClockKey = ClockKey(0x5554);

/// The key of this host's clock in this boot: the boot's id folded to 64 bits, the top bit set so it meets no fixed
/// key.
///
/// [`HOST_CLOCK`] where the boot has no id to read: off Linux and Android, or with `/proc` not mounted.
///
/// The host clock counts from boot, so two hosts, or two boots of one, have clocks that no fixed offset relates: a
/// key per host and boot keeps a reader from taking one for the other.
pub fn host_clock_key() -> ClockKey {
    static KEY: OnceLock<ClockKey> = OnceLock::new();
    *KEY.get_or_init(|| boot_id().and_then(boot_key).unwrap_or(HOST_CLOCK))
}

/// The key of the boot whose id is `id`.
fn boot_key(id: u128) -> Option<ClockKey> {
    let folded = u64::try_from((id >> 64) ^ (id & u128::from(u64::MAX))).ok()?;
    Some(ClockKey(folded | 1 << 63))
}

/// The id of this boot, if the system names it.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn boot_id() -> Option<u128> {
    let text = std::fs::read_to_string(BOOT_ID_PATH).ok()?;
    parse_boot_id(&text)
}

/// The id of this boot, if the system names it.
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn boot_id() -> Option<u128> {
    None
}

/// A UUID's 128 bits from its text, dashes and a line end allowed.
#[cfg_attr(
    not(any(target_os = "linux", target_os = "android")),
    expect(dead_code, reason = "only Linux names its boot by a UUID text")
)]
fn parse_boot_id(text: &str) -> Option<u128> {
    let hex: String = text.trim().chars().filter(|c| *c != '-').collect();
    (hex.len() == 32).then(|| u128::from_str_radix(&hex, 16).ok()).flatten()
}

/// The host clock's tick now: nanoseconds of the clock the runs' lanes are on, on [`host_clock_key`].
///
/// A round trip to a peer reads it when it sends and when the reply comes ([`crate::peers::RoundTrip`]).
pub fn host_tick() -> Tick {
    Tick(host_now())
}

/// The host clock: 1 GHz from boot, one tick its resolution. A tick is a nanosecond of `CLOCK_MONOTONIC`, the
/// clock `std::time::Instant` reads on Linux.
pub(crate) fn host_clock() -> Result<Clock, ClockError> {
    Clock::with_tick_resolution(
        host_clock_key(),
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
        ClockMap::new(MARKS_CLOCK, host_clock_key(), vec![segment]).map_err(WriteError::Map)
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
        assert_eq!(map.to(), host_clock_key(), "to the host clock");
    }

    #[test]
    fn a_boot_id_gives_a_key_of_its_own() {
        let id = parse_boot_id("0f4e8d6c-1a2b-4c3d-9e8f-7a6b5c4d3e2f\n").unwrap();
        assert_eq!(id, 0x0f4e_8d6c_1a2b_4c3d_9e8f_7a6b_5c4d_3e2f, "the UUID's bits");
        let key = boot_key(id).unwrap();
        assert_eq!(
            key.0,
            (0x0f4e_8d6c_1a2b_4c3d ^ 0x9e8f_7a6b_5c4d_3e2f) | 1 << 63,
            "folded, top bit set"
        );
        assert_ne!(boot_key(id ^ 1), Some(key), "another boot, another key");
        assert_eq!(parse_boot_id("not a uuid"), None);
        assert_eq!(parse_boot_id("0f4e8d6c"), None, "too short");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_linux_host_names_its_clock_by_its_boot() {
        let key = host_clock_key();
        assert_ne!(key, HOST_CLOCK, "the boot id is read");
        assert_eq!(key.0 >> 63, 1, "apart from the fixed keys");
        assert_eq!(host_clock_key(), key, "the same for the whole process");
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
