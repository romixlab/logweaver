//! Times of questions and answers: UTC, whatever clocks the logs are on.

use shrink_wrap::prelude::*;

/// A point in UTC: nanoseconds since the Unix epoch, as the ticks of logweaver's UTC clock.
#[derive_shrink_wrap(
    borrowed,
    owned,
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize),
    sized
)]
pub struct Utc(pub i64);

/// A stretch of UTC, from its first point up to but without its last.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize))]
pub struct Window {
    /// Its first point.
    pub from: Utc,
    /// The point it ends before.
    pub to: Utc,
}

impl Window {
    /// Whether `at` lies in it.
    pub const fn holds(self, at: Utc) -> bool {
        self.from.0 <= at.0 && at.0 < self.to.0
    }

    /// Whether it shares a point with the closed stretch from `first` to `last`.
    pub const fn touches(self, first: Utc, last: Utc) -> bool {
        first.0 < self.to.0 && self.from.0 <= last.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Utc, Window};

    #[test]
    fn a_window_holds_its_start_and_not_its_end() {
        let window = Window {
            from: Utc(10),
            to: Utc(20),
        };
        assert!(window.holds(Utc(10)), "its start is in it");
        assert!(!window.holds(Utc(20)), "its end is not");
        assert!(window.touches(Utc(0), Utc(10)), "a run that ends at its start");
        assert!(!window.touches(Utc(20), Utc(30)), "a run that starts at its end");
    }
}
