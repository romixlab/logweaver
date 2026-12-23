//! Callsite definitions: what a kind of record is, written into a run before its first record.

use shrink_wrap::prelude::*;

use crate::{Level, Privacy};

/// Fields a callsite declares at most: an argument's tag holds the field's index in 5 bits.
pub const FIELDS_MAX: usize = 32;

/// A callsite's number in a run, from 1 in the order of first records; a record names its callsite by it.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash),
    transparent,
    validate = CallsiteId::validate
)]
pub struct CallsiteId(u32);

impl CallsiteId {
    /// The id numbered `id`; `None` for 0, which no callsite has.
    pub const fn new(id: u32) -> Option<Self> {
        if id == 0 { None } else { Some(Self(id)) }
    }

    /// Its number.
    pub const fn get(self) -> u32 {
        self.0
    }

    fn validate(&self) -> Result<(), ShrinkWrapError> {
        if self.0 == 0 {
            Err(ShrinkWrapError::SubtypeOutOfRange)
        } else {
            Ok(())
        }
    }
}

/// Whether a callsite's records have a duration.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash),
    ww_repr = u4
)]
pub enum MarkKind {
    /// From a start to an end: on one thread, or an async span's on any.
    Span,
    /// One point in time: its start and end are the same.
    Instant,
}

/// The kind of value a field holds.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Clone, Copy, Debug, PartialEq, Eq, Hash),
    ww_repr = u4
)]
pub enum ArgKind {
    /// An unsigned integer.
    U64,
    /// A signed integer.
    I64,
    /// A floating-point number.
    F64,
    /// True or false.
    Bool,
    /// Text.
    Str,
    /// Bytes.
    Bytes,
    /// Any of the above, known only from each argument's tag: a field of a `tracing` callsite.
    Any,
}

/// A field of a callsite: the name of one argument and the kind of its value.
#[derive_shrink_wrap(
    owned(feature = "std"),
    derive(Clone, Debug, PartialEq, Eq, Hash),
    derive_borrowed(Copy)
)]
pub struct FieldDef<'i> {
    /// Its name, a Rust identifier as the code writes it.
    pub name: &'i str,
    /// The kind of its values.
    pub kind: ArgKind,
    /// Who may see its values.
    #[since = "w1.6"]
    #[default = Privacy::Unmarked]
    pub privacy: Privacy,
}

/// A callsite's definition: its name, kind, level, place, message and fields.
///
/// A run holds the definition of each callsite before its first record, so a reader needs no binary to name a record
/// and its arguments.
#[derive_shrink_wrap(owned(feature = "std"), derive(Clone, Debug, PartialEq, Eq))]
pub struct CallsiteDef<'i> {
    /// Its number, which its records name.
    pub id: CallsiteId,
    /// Its name, dotted with the area first: `store.read`.
    pub name: &'i str,
    /// Whether its records are spans or instants.
    pub kind: MarkKind,
    /// Its level.
    pub level: Level,
    /// The module it is declared in, as `module_path!()` gives it; empty when not known.
    pub target: &'i str,
    /// The file it is declared in, as `file!()` gives it; empty when not known.
    pub file: &'i str,
    /// The line it is declared at; 0 when not known.
    pub line: u32,
    /// Its message: text with the fields' names in braces, put together when a record is read; empty when none.
    pub message: &'i str,
    /// Its fields, by the index an argument's tag holds; at most [`FIELDS_MAX`].
    pub fields: MaxLen<RefVec<'i, FieldDef<'i>>, FIELDS_MAX>,
}
