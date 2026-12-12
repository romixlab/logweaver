//! Calendar periods in a time zone, and the label of the period a time lies in.

use std::fmt;

use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};

/// The time zone a [`Period`]'s boundaries lie in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    /// The machine's zone, as [`Now::zone`](super::Now::zone) gives it: a day is 23 or 25 hours long when daylight
    /// saving time begins or ends.
    Local,
    /// UTC.
    Utc,
    /// A fixed offset from UTC.
    Fixed(Offset),
}

impl Zone {
    /// The civil time on this zone's clocks at `at`, with `local` the machine's zone.
    fn civil(self, at: Timestamp, local: &TimeZone) -> DateTime {
        match self {
            Self::Local => local.to_datetime(at),
            Self::Utc => Offset::UTC.to_datetime(at),
            Self::Fixed(offset) => offset.to_datetime(at),
        }
    }
}

/// A calendar period whose boundaries cut: an hour, a day, a week from Monday or a month, in a zone.
///
/// The boundaries are those of the zone's clocks: a local day ends at local midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    /// From one full hour of the zone's clocks to the next.
    Hour(Zone),
    /// From midnight to midnight.
    Day(Zone),
    /// An ISO week: from Monday's midnight to the next Monday's.
    Week(Zone),
    /// From the first day's midnight to the next month's.
    Month(Zone),
}

impl Period {
    /// The label of the period that `at` lies in, with `local` the machine's zone for [`Zone::Local`].
    pub fn label(self, at: Timestamp, local: &TimeZone) -> Label {
        let (kind, zone) = match self {
            Self::Hour(zone) => (Kind::Hour, zone),
            Self::Day(zone) => (Kind::Day, zone),
            Self::Week(zone) => (Kind::Week, zone),
            Self::Month(zone) => (Kind::Month, zone),
        };
        let civil = zone.civil(at, local);
        let parts = match kind {
            Kind::Hour => [
                civil.year(),
                civil.month().into(),
                civil.day().into(),
                civil.hour().into(),
            ],
            Kind::Day => [civil.year(), civil.month().into(), civil.day().into(), 0],
            Kind::Week => {
                let week = civil.date().iso_week_date();
                [week.year(), week.week().into(), 0, 0]
            }
            Kind::Month => [civil.year(), civil.month().into(), 0, 0],
        };
        Label { kind, parts }
    }
}

/// Which kind of period a [`Label`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kind {
    Hour,
    Day,
    Week,
    Month,
}

/// The name of one period on the zone's clocks: `2026-12-12T13`, `2026-12-12`, `2026-W50` or `2026-12`.
///
/// Labels of one [`Period`] order as their periods do. A wall clock that repeats an hour, when daylight saving time
/// ends or when it is set back, repeats its label too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Label {
    kind: Kind,
    /// Year, then month, day and hour, or ISO week year and week; unused parts are 0.
    parts: [i16; 4],
}

impl fmt::Display for Label {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [year, b, c, d] = self.parts;
        match self.kind {
            Kind::Hour => write!(f, "{year:04}-{b:02}-{c:02}T{d:02}"),
            Kind::Day => write!(f, "{year:04}-{b:02}-{c:02}"),
            Kind::Week => write!(f, "{year:04}-W{b:02}"),
            Kind::Month => write!(f, "{year:04}-{b:02}"),
        }
    }
}
