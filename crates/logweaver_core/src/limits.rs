//! The limits a run's writer kept to.

use exact_units::{Count, units};
use shrink_wrap::prelude::*;

/// The limits of the writer of a run, saved once on each piece of it.
///
/// A reader tells from them whether the run was full: a record that needs a lane past the limit is lost.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Clone, Copy, Debug, PartialEq, Eq, Hash))]
pub struct WriterLimits {
    /// Lanes, of all threads and depths and of async spans, the run holds at most.
    pub lanes_max: Count<units::Item, u32>,
}
