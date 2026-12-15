//! What can go wrong while writing a run.

use std::fmt;

use eventfull_store::StoreError;
use eventfull_time::{ClockError, MapError};
use exact_units::{Millis, Nanos};

/// Why the writer could not write something.
#[derive(Debug)]
pub enum WriteError {
    /// The store refused or failed.
    Store(StoreError),
    /// A clock definition was refused.
    Clock(ClockError),
    /// A clock map was refused: the marks' clock to the host clock.
    Map(MapError),
    /// An item did not encode.
    Encode(shrink_wrap::Error),
    /// A time of the marks, in ns since their epoch, lies outside the host clock's range.
    Time {
        /// The time.
        at: Nanos<u64>,
    },
    /// The wall clock reads before the Unix epoch, or past the range of a UTC tick (the year 2262).
    WallTime,
    /// A record is deeper than [`crate::Settings::depth_max`].
    TooDeep {
        /// Its depth.
        depth: u16,
    },
    /// A record needs a lane past [`crate::Settings::lanes_max`].
    TooManyLanes,
    /// [`crate::Settings::sample_every`] is 0, or longer than the host clock's range.
    SampleEvery {
        /// The setting.
        every: Millis<u64>,
    },
    /// A thread's records did not read back to their end: the marks' buffers hold only what the marks wrote, so
    /// this is a broken invariant of the marks crate.
    Broken,
    /// The project lists no piece being written: it is not kept in piece files.
    NoPiece,
    /// The size of the piece being written could not be read from its file.
    PieceSize(std::io::Error),
    /// The echo's thread could not be started ([`crate::Echo`]).
    Echo(std::io::Error),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store refused or failed"),
            Self::Clock(_) => f.write_str("a clock was refused"),
            Self::Map(_) => f.write_str("a clock map was refused"),
            Self::Encode(_) => f.write_str("an item did not encode"),
            Self::Time { at } => write!(f, "marks time {} ns is outside the host clock's range", at.get()),
            Self::WallTime => f.write_str("the wall clock reads outside the UTC clock's range"),
            Self::TooDeep { depth } => write!(f, "a record at depth {depth} is past the writer's depth_max"),
            Self::TooManyLanes => f.write_str("a record needs a lane past the writer's lanes_max"),
            Self::SampleEvery { every } => write!(f, "sample_every of {} ms is 0 or too long", every.get()),
            Self::Broken => f.write_str("a thread's records did not read back"),
            Self::NoPiece => f.write_str("the project lists no piece being written"),
            Self::PieceSize(_) => f.write_str("the size of the piece being written could not be read"),
            Self::Echo(_) => f.write_str("the echo's thread could not be started"),
        }
    }
}

impl std::error::Error for WriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Clock(e) => Some(e),
            Self::Map(e) => Some(e),
            Self::Encode(e) => Some(e),
            Self::PieceSize(e) | Self::Echo(e) => Some(e),
            Self::Time { .. }
            | Self::WallTime
            | Self::TooDeep { .. }
            | Self::TooManyLanes
            | Self::SampleEvery { .. }
            | Self::Broken
            | Self::NoPiece => None,
        }
    }
}

impl From<StoreError> for WriteError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<ClockError> for WriteError {
    fn from(e: ClockError) -> Self {
        Self::Clock(e)
    }
}

impl From<shrink_wrap::Error> for WriteError {
    fn from(e: shrink_wrap::Error) -> Self {
        Self::Encode(e)
    }
}
