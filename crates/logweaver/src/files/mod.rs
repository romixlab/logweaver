//! When a run's project is cut into a new piece, and which old pieces are trimmed.
//!
//! A run is written into the pieces of one project, oldest first. [`Cut`] says when the piece being written is
//! closed and a new one begun: at a calendar [`Period`]'s boundary, at a size or at an age; any trigger cuts.
//! [`Keep`] says how many of the oldest pieces go: by the age of their last record, by the bytes of all pieces and by
//! their count; each limit trims until it holds. [`CutRule`] and [`KeepRule`] take policies of the application's own.
//!
//! Everything here is a decision over the facts of pieces ([`Piece`]) at a time ([`Now`]): nothing is read or
//! written. The caller injects the time ([`NowSource`]), so a test sets any day, zone or clock jump.
//!
//! ```
//! use exact_units::{Bytes, Secs};
//! use logweaver::files::{Cut, CutRule, Keep, Now, Piece, Tick, TimeZone, Timestamp, pieces_to_trim};
//!
//! let day = |at: &str| at.parse::<Timestamp>().expect("a time");
//! let piece = |first: &str, last: &str| Piece {
//!     bytes: Bytes::new(1000),
//!     wall_first: day(first),
//!     wall_last: day(last),
//!     host_began: None,
//!     host_closed: None,
//! };
//! let pieces = [
//!     piece("2026-12-10T00:00Z", "2026-12-10T23:59Z"),
//!     piece("2026-12-11T00:00Z", "2026-12-11T23:59Z"),
//!     piece("2026-12-12T00:00Z", "2026-12-12T09:00Z"),
//! ];
//! let now = Now { wall: day("2026-12-12T09:00Z"), host: Tick(0), zone: TimeZone::UTC };
//!
//! assert!(!Cut::default().due(&pieces[2], &now));
//! let keep = Keep { age_max: Some(Secs::new(86_400)), ..Keep::default() };
//! assert_eq!(pieces_to_trim(&keep, &pieces, &now), 1);
//! ```

mod cut;
mod keep;
mod period;

use exact_units::Bytes;

pub use cut::{CUT_AGE_MAX_DEFAULT, CUT_BYTES_MAX_DEFAULT, CUT_PERIOD_DEFAULT, Cut, CutRule};
pub use eventfull_time::Tick;
pub use jiff::Timestamp;
pub use jiff::tz::{Offset, TimeZone};
pub use keep::{KEEP_AGE_MAX_DEFAULT, KEEP_BYTES_MAX_DEFAULT, KEEP_PIECES_MAX_DEFAULT, Keep, KeepRule, pieces_to_trim};
pub use period::{Label, Period, Zone};

use crate::clock::host_now;

/// The time a decision is made at: the wall time, the host clock and the machine's time zone.
///
/// [`Now::system`] reads them; a test builds one.
#[derive(Clone, Debug)]
pub struct Now {
    /// The wall time, in UTC.
    pub wall: Timestamp,
    /// The host's monotonic clock ([`crate::host_clock_key`]): nanoseconds since boot, unmoved by a wall clock step.
    pub host: Tick,
    /// The machine's time zone, which [`Zone::Local`] stands for.
    pub zone: TimeZone,
}

impl Now {
    /// The wall time, the host clock and the system's time zone as they are now.
    ///
    /// The zone is the one `TZ` names, else the system's (`/etc/localtime` on Unix); UTC when neither can be read.
    pub fn system() -> Self {
        Self {
            wall: Timestamp::now(),
            host: Tick(host_now()),
            zone: TimeZone::system(),
        }
    }
}

/// Where the time of a cut or a trim comes from: [`SystemNow`], or a test's own.
pub trait NowSource: Send + Sync {
    /// The time now.
    fn now(&self) -> Now;
}

/// The system's time: [`Now::system`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemNow;

impl NowSource for SystemNow {
    fn now(&self) -> Now {
        Now::system()
    }
}

/// What a decision knows of one piece of a project.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The piece's size on disk.
    pub bytes: Bytes<u64>,
    /// The wall time of its first record, or of its start when it holds none yet: its calendar [`Period`].
    pub wall_first: Timestamp,
    /// The wall time of its last record, or of its start when it holds none: its age for [`Keep`].
    pub wall_last: Timestamp,
    /// The host clock at its start, when it began since the machine's boot.
    pub host_began: Option<Tick>,
    /// The host clock at its close, when it was closed since the machine's boot; `None` for the piece being written.
    pub host_closed: Option<Tick>,
}

/// Nanoseconds from `earlier` to `later` on the host clock; negative when `later` lies before.
fn host_elapsed_ns(earlier: Tick, later: Tick) -> i128 {
    // Exact: two i64 differ by far less than i128 holds.
    i128::from(later.0).saturating_sub(i128::from(earlier.0))
}

/// Nanoseconds from `earlier` to `later` on the wall clock; negative when `later` lies before.
fn wall_elapsed_ns(earlier: Timestamp, later: Timestamp) -> i128 {
    later.duration_since(earlier).as_nanos()
}

/// `secs` in nanoseconds.
fn secs_ns(secs: exact_units::Secs<u64>) -> i128 {
    // Exact: a u64 of seconds in ns is far less than i128 holds.
    i128::from(secs.get()).saturating_mul(1_000_000_000)
}
