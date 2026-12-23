//! Who may see a field's values: the mark a callsite's field carries, and the shape shown in a value's place.

use core::fmt;

use shrink_wrap::prelude::*;

use crate::Value;

/// What every reader sees in the place of a [`Privacy::Secret`] field's value.
pub const SECRET_SHOWN: &str = "<secret>";

/// Who may see the values of a field, as its callsite declares it.
///
/// ```
/// use logweaver_core::{Privacy, Value};
///
/// assert_eq!(Privacy::Unmarked.of(Value::U64(7)), Privacy::Plain);
/// assert_eq!(Privacy::Unmarked.of(Value::Str("a name")), Privacy::Private);
/// ```
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash),
    ww_repr = u4
)]
pub enum Privacy {
    /// The callsite does not say: a number or a bool is plain, text and bytes are private ([`Privacy::of`]).
    ///
    /// A forgotten mark so hides too much, never too little.
    Unmarked,
    /// Anyone who reads the log: a count, a choice, an id.
    Plain,
    /// Readers allowed to see private values; others see its [`Shape`]: a name, a path, free text.
    Private,
    /// Nobody: no value of it is ever written.
    Secret,
}

impl Privacy {
    /// What holds for `value` in a field marked so: never [`Privacy::Unmarked`].
    pub const fn of(self, value: Value<'_>) -> Self {
        match (self, value) {
            (Self::Unmarked, Value::Str(_) | Value::Bytes(_)) => Self::Private,
            (Self::Unmarked, _) => Self::Plain,
            (marked, _) => marked,
        }
    }

    /// Whether no value of a field marked so is ever written: a secret one, and one of a mark this version does not
    /// know, which may hide more than any it knows.
    pub const fn is_secret(self) -> bool {
        matches!(self, Self::Secret | Self::Unknown(_))
    }
}

/// What a reader who may not see a value sees in its place: its kind, and the length of text and bytes.
///
/// ```
/// use logweaver_core::{Shape, Value};
///
/// assert_eq!(Shape::of(Value::Str("a name")).to_string(), "<text, 6 bytes>");
/// assert_eq!(Shape::of(Value::Bool(true)).to_string(), "<bool>");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    kind: &'static str,
    len: Option<usize>,
}

impl Shape {
    /// The shape of `value`.
    pub const fn of(value: Value<'_>) -> Self {
        let (kind, len) = match value {
            Value::U64(_) | Value::I64(_) | Value::F64(_) => ("number", None),
            Value::Bool(_) => ("bool", None),
            Value::Str(text) => ("text", Some(text.len())),
            Value::Bytes(bytes) => ("binary", Some(bytes.len())),
        };
        Self { kind, len }
    }
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.len {
            Some(len) => write!(f, "<{}, {len} bytes>", self.kind),
            None => write!(f, "<{}>", self.kind),
        }
    }
}
