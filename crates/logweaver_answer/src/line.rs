//! One record as a line: when, where, how bad, and its message with the values the asker may see.

use exact_units::{Count, Nanos, units};
use logweaver_core::{Level, SpanId, TraceId};
use shrink_wrap::prelude::*;

use crate::kind::KindOwned;
use crate::time::Utc;

/// A record of a run, or an entry of another source, as the asker may see it.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct LineOwned {
    /// When: an instant's time, a span's start.
    pub at: Utc,
    /// How far `at` may be off from UTC; `None` when the source does not say.
    pub error: Option<Nanos<u64>>,
    /// Which log it is from.
    pub place: PlaceOwned,
    /// Its level.
    #[serde(serialize_with = "crate::hex::level")]
    pub level: Level,
    /// Its target: the module or the name its callsite gives.
    pub target: String,
    /// The callsite's message before its values are put in, or its name ([`Kind::text`](crate::Kind::text)).
    pub kind: String,
    /// The message with its values put in.
    pub message: String,
    /// The fields in the callsite's order, those in the message too.
    pub fields: Vec<FieldOwned>,
    /// The thread that logged it; empty when the source does not say.
    pub thread: String,
    /// The trace it belongs to: its own, else that of the nearest span around it.
    #[serde(serialize_with = "crate::hex::id")]
    pub trace: Option<TraceId>,
    /// Its span id.
    #[serde(serialize_with = "crate::hex::id")]
    pub span: Option<SpanId>,
    /// The span around it, or the one it continues from another thread or process.
    #[serde(serialize_with = "crate::hex::id")]
    pub parent: Option<SpanId>,
    /// How long a span took; `None` for an instant.
    pub elapsed: Option<Nanos<u64>>,
    /// The repeats folded into this line, which is the first; `None` for a line that stands alone.
    pub repeats: Option<Repeats>,
}

impl LineOwned {
    /// Its kind: what it shares with its repeats.
    pub fn kind(&self) -> KindOwned {
        KindOwned {
            unit: self.place.unit.clone(),
            target: self.target.clone(),
            text: self.kind.clone(),
        }
    }

    /// The value of field `name` when the asker may see it.
    pub fn field(&self, name: &str) -> Option<&str> {
        let field = self.fields.iter().find(|f| f.name == name)?;
        match &field.value {
            ShownOwned::Value(value) => Some(value),
            _ => None,
        }
    }
}

/// Where a line is from.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize))]
pub struct PlaceOwned {
    /// The PC's name.
    pub host: String,
    /// The program's unit name.
    pub unit: String,
    /// The kind of source.
    pub source: SourceKind,
    /// The run it is from, by its id as text; empty for a source without runs.
    pub run: String,
}

/// The kinds of source.
#[derive_shrink_wrap(
    borrowed,
    owned,
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize),
    ww_repr = u4
)]
pub enum SourceKind {
    /// A program's run, written by logweaver.
    Run,
    /// The systemd journal.
    Journal,
}

/// A field of a line.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct FieldOwned {
    /// Its name.
    pub name: String,
    /// Its value, or its shape.
    pub value: ShownOwned,
}

/// A value as the asker may see it.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum ShownOwned {
    /// The value as text.
    Value(String),
    /// The shape of a value the asker may not see: `<text, 6 bytes>`.
    Hidden(String),
}

/// Lines of one kind folded into their first.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize))]
pub struct Repeats {
    /// How many lines, the first included.
    pub count: Count<units::Line, u64>,
    /// When the last one was.
    pub last: Utc,
}
