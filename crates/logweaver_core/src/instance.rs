//! Which project of its application a run was started in.

use shrink_wrap::prelude::*;

/// Which project of its application a run was started in: the run record's application item.
///
/// An application writes one project per instance. Without an instance id, a start takes the first project no other
/// process holds: the application's own, then the ones numbered `_1`, `_2` and on. With an id, it takes that
/// instance's project, and a numbered one only when another process holds it. A project that cannot be opened, or that a
/// build with another file format began, is passed over too.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq), derive_borrowed(Copy))]
pub struct Instance<'i> {
    /// The instance id the application named; `None` for none.
    pub id: Option<&'i str>,
    /// The projects passed over, held by other processes or left for what they hold: 0 when the run is in the first one tried.
    pub fallback: u16,
}
