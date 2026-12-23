//! What makes two lines the same kind: their program, target and message before its values are put in.

use shrink_wrap::prelude::*;

/// A kind of line: lines of one kind differ in their values only.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize))]
pub struct KindOwned {
    /// The program's unit name.
    pub unit: String,
    /// The target of its callsite.
    pub target: String,
    /// The callsite's message with its fields in braces, or its name. A source without callsites puts `#` for each
    /// number of the message. It holds no value, so it is never private in a run; a journal's is subject to sight.
    pub text: String,
}
