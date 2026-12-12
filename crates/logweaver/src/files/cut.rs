//! When the piece being written is closed and a new one begun.

use eventfull_store::PROJECT_CUT_BYTES_DEFAULT;
use exact_units::{Bytes, Secs};

use super::{Label, Now, Period, Piece, Zone, host_elapsed_ns, secs_ns, wall_elapsed_ns};

/// [`Cut::period`] unless the application sets one: a day of the machine's zone.
pub const CUT_PERIOD_DEFAULT: Option<Period> = Some(Period::Day(Zone::Local));

/// [`Cut::bytes_max`] unless the application sets one: eventfull's cut size of a project, 64 MiB.
pub const CUT_BYTES_MAX_DEFAULT: Option<Bytes<u64>> = Some(PROJECT_CUT_BYTES_DEFAULT);

/// [`Cut::age_max`] unless the application sets one: none, the period and the size cut.
pub const CUT_AGE_MAX_DEFAULT: Option<Secs<u64>> = None;

/// A policy that says when the piece being written is closed and a new one begun.
pub trait CutRule: Send {
    /// Whether `piece`, the one being written, is closed at `now`.
    fn due(&self, piece: &Piece, now: &Now) -> bool;

    /// The label of the piece a cut at `now` begins, which its file is named with; `None` keeps the label in force.
    fn label(&self, now: &Now) -> Option<Label> {
        let _ = now;
        None
    }
}

/// Cut at a calendar period's boundary, at a size or at an age: any trigger set cuts.
///
/// [`Cut::default`] cuts at the machine's midnight and at 64 MiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    /// A cut when `now` lies in a later period than the piece's first record.
    ///
    /// A wall clock set back never cuts: the period of `now` must be later, not only other. So one label is cut
    /// into once, also when the clock repeats an hour.
    pub period: Option<Period>,
    /// A cut once the piece holds this many bytes.
    pub bytes_max: Option<Bytes<u64>>,
    /// A cut once this long has passed since the piece began: on the host clock when it began since boot, else on
    /// the wall clock since its first record.
    pub age_max: Option<Secs<u64>>,
}

impl Cut {
    /// Cut at no trigger: the piece being written grows until another rule cuts.
    pub const NEVER: Self = Self {
        period: None,
        bytes_max: None,
        age_max: None,
    };
}

impl Default for Cut {
    fn default() -> Self {
        Self {
            period: CUT_PERIOD_DEFAULT,
            bytes_max: CUT_BYTES_MAX_DEFAULT,
            age_max: CUT_AGE_MAX_DEFAULT,
        }
    }
}

impl CutRule for Cut {
    fn due(&self, piece: &Piece, now: &Now) -> bool {
        let by_period = self
            .period
            .is_some_and(|period| period.label(now.wall, &now.zone) > period.label(piece.wall_first, &now.zone));
        let by_bytes = self.bytes_max.is_some_and(|max| piece.bytes.get() >= max.get());
        let by_age = self.age_max.is_some_and(|max| {
            let age_ns = match piece.host_began {
                Some(began) => host_elapsed_ns(began, now.host),
                None => wall_elapsed_ns(piece.wall_first, now.wall),
            };
            age_ns >= secs_ns(max)
        });
        by_period || by_bytes || by_age
    }

    /// The label of the period `now` lies in, when a period is set.
    fn label(&self, now: &Now) -> Option<Label> {
        self.period.map(|period| period.label(now.wall, &now.zone))
    }
}
