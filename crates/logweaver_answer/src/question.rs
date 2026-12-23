//! What is asked: a window, what it is about, what is wanted and how much may be read and given.

use exact_units::{Bytes, Count, units};
use logweaver_core::{Level, TraceId};
use shrink_wrap::prelude::*;

use crate::time::{Utc, Window};

/// A question about the logs of a PC.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct QuestionOwned {
    /// The stretch of time it looks at.
    pub window: Window,
    /// The moment of interest inside the window: the failures nearest to it come first. `None` for none.
    pub at: Option<Utc>,
    /// Which lines it is about.
    pub about: AboutOwned,
    /// What is wanted of them.
    pub wanted: Wanted,
    /// How much is read and given at most.
    pub limits: Limits,
}

/// Which lines a question is about: those that pass every part given. The default is about all lines.
///
/// A part on a field or on text matches what the asker may see: a hidden value matches nothing.
#[derive_shrink_wrap(owned, derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize))]
pub struct AboutOwned {
    /// Programs by unit name; none for all.
    pub units: Vec<String>,
    /// The least important level that passes; `None` for every level.
    #[serde(serialize_with = "crate::hex::level_opt")]
    pub level: Option<Level>,
    /// Targets by prefix, at a `::` boundary; none for all.
    pub targets: Vec<String>,
    /// Fields that all have these values.
    pub fields: Vec<FieldIsOwned>,
    /// Text the line's message or a shown field holds, case ignored.
    pub text: Option<String>,
    /// The trace the line belongs to.
    #[serde(serialize_with = "crate::hex::id")]
    pub trace: Option<TraceId>,
}

/// A field and the value it has to have, as the value is shown.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct FieldIsOwned {
    /// The field's name.
    pub name: String,
    /// Its value as text.
    pub value: String,
}

/// What a question wants.
#[derive_shrink_wrap(
    borrowed,
    owned,
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize),
    ww_repr = u4
)]
pub enum Wanted {
    /// Everything about the failures of the window: cause, trace, changes before, what else failed, since when.
    Why,
    /// The lines themselves.
    Lines {
        /// Which come first, and so which are left when the answer is cut.
        order: Order,
        /// Repeats of a line follow as a count ([`crate::Line::repeats`]).
        fold: bool,
    },
    /// The failures by kind with their causes.
    Errors,
    /// The runs that touch the window and how they ended.
    Runs,
    /// What changed: installs, settings, units started and stopped.
    Changes,
    /// Since when and how often each kind of failure occurs.
    History,
    /// What logged regularly and stopped.
    Quiet,
    /// The slowest requests and where their time went.
    Slow,
    /// The runs that touch the window, each with the lanes it uses ([`crate::RunInfo::lanes`]).
    #[since = "w1.1"]
    Lanes,
}

/// Which lines come first.
#[derive_shrink_wrap(
    borrowed,
    owned,
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize),
    ww_repr = u4
)]
pub enum Order {
    /// The oldest.
    Oldest,
    /// The newest.
    Newest,
}

/// How much a question reads and gives at most. What a limit cuts is named in the answer ([`crate::Gap::Cut`]).
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize))]
pub struct Limits {
    /// Items of each list of the answer.
    pub given_max: Count<units::Item, u32>,
    /// Records looked at in one pass over one source, those the filter refuses too.
    pub read_max: Count<units::Record, u64>,
    /// Bytes of one text of the answer; a longer one ends in `…`.
    pub text_max: Bytes<u32>,
}

impl Default for Limits {
    /// 200 items a list, 50 million records read, 8 KiB a text.
    fn default() -> Self {
        Self {
            given_max: Count::new(200),
            read_max: Count::new(50_000_000),
            text_max: Bytes::new(8 << 10),
        }
    }
}

/// What the asker may see. Whoever answers decides it; a question cannot ask for it.
#[derive_shrink_wrap(
    borrowed,
    owned,
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize),
    ww_repr = u4
)]
pub enum Sight {
    /// Plain values only; a private one is shown as its shape.
    Plain,
    /// Private values too. A secret is never written, so it is never seen.
    Private,
}
