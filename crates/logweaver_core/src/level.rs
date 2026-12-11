//! How much a record matters, from errors to the finest trace.

use shrink_wrap::prelude::*;

/// A record's level: an error matters most, a trace least.
///
/// Levels order from [`Level::Error`] up to [`Level::Trace`], so a filter that keeps a level keeps every level below it:
/// `level <= max`. Saved in 3 bits, [`Level::Error`] as 0 to [`Level::Trace`] as 4; the set is complete, so no level is
/// ever added. A filter holds its [`Level::rank`], where 0 means no level.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash),
    sized,
    ww_repr = u3
)]
pub enum Level {
    /// Something failed and was not handled.
    Error,
    /// Something went wrong and was handled, or will fail later.
    Warn,
    /// A step a person reading the run wants to see.
    Info,
    /// Detail for whoever debugs the code.
    Debug,
    /// The finest detail: every call, every span of a hot path.
    Trace,
}

impl Level {
    /// Every level, from [`Level::Error`] to [`Level::Trace`].
    pub const ALL: [Self; 5] = [Self::Error, Self::Warn, Self::Info, Self::Debug, Self::Trace];

    /// Its rank in a filter: 1 for [`Level::Error`] to 5 for [`Level::Trace`].
    #[inline]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Error => 1,
            Self::Warn => 2,
            Self::Info => 3,
            Self::Debug => 4,
            Self::Trace => 5,
        }
    }

    /// The level of a rank; `None` for 0 and for ranks past [`Level::Trace`].
    #[inline]
    pub const fn from_rank(rank: u8) -> Option<Self> {
        match rank {
            1 => Some(Self::Error),
            2 => Some(Self::Warn),
            3 => Some(Self::Info),
            4 => Some(Self::Debug),
            5 => Some(Self::Trace),
            _ => None,
        }
    }

    /// Its name in capitals, as log lines print it: `ERROR` to `TRACE`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

impl core::fmt::Display for Level {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::Level;

    #[test]
    fn rank_round_trips_and_orders() {
        for level in Level::ALL {
            assert_eq!(
                Level::from_rank(level.rank()),
                Some(level),
                "{level} round-trips its rank"
            );
        }
        assert_eq!(Level::from_rank(0), None, "0 is no level");
        assert_eq!(Level::from_rank(6), None, "past trace is no level");
        let ranks = Level::ALL.map(Level::rank);
        assert_eq!(ranks, [1, 2, 3, 4, 5], "the ranks of a filter");
        assert!(
            Level::Error < Level::Trace,
            "a filter keeps a level and every level below it"
        );
    }
}
