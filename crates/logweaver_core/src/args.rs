//! A record's arguments as saved: each one a tag byte, then its value.
//!
//! The tag holds the field's index in its upper 5 bits and the value's kind in its lower 3 ([`ValueKind`]). A number
//! follows as 8 bytes little-endian, a bool as 1 byte, text and bytes as a 1-byte length and the bytes,
//! long text as a 2-byte length and the text. A reader
//! splits the arguments without the callsite's definition, so a field of [`crate::ArgKind::Any`] needs nothing more.

/// How far a tag's field index is shifted past its kind.
const FIELD_SHIFT: u32 = 3;
/// The bits of a tag that hold the value's kind.
const KIND_MASK: u8 = 0b111;
/// Field indices a tag holds: the 5 bits above the kind.
const FIELD_END: u8 = u8::MAX.wrapping_shr(FIELD_SHIFT).wrapping_add(1);

#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const _: () = assert!(
    crate::FIELDS_MAX == FIELD_END as usize,
    "a tag holds the index of every field a callsite declares"
);

/// The kind of an argument's value, as the lower 3 bits of its tag hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueKind {
    /// An unsigned integer, 8 bytes.
    U64,
    /// A signed integer, 8 bytes.
    I64,
    /// A floating-point number, 8 bytes.
    F64,
    /// True or false, 1 byte.
    Bool,
    /// Text, UTF-8 after a 1-byte length.
    Str,
    /// Bytes after a 1-byte length.
    Bytes,
    /// Text of any length up to 65 535 bytes, UTF-8 after a 2-byte little-endian length; it reads back as
    /// [`Value::Str`]. An error's whole cause in a warn or error record.
    LongStr,
}

impl ValueKind {
    /// Its code in a tag.
    pub const fn code(self) -> u8 {
        match self {
            Self::U64 => 0,
            Self::I64 => 1,
            Self::F64 => 2,
            Self::Bool => 3,
            Self::Str => 4,
            Self::Bytes => 5,
            Self::LongStr => 6,
        }
    }

    /// The kind of a tag's code; `None` for a code no kind has.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::U64),
            1 => Some(Self::I64),
            2 => Some(Self::F64),
            3 => Some(Self::Bool),
            4 => Some(Self::Str),
            5 => Some(Self::Bytes),
            6 => Some(Self::LongStr),
            _ => None,
        }
    }

    /// The tag of an argument of field `field` holding a value of this kind; `None` for a field past
    /// [`crate::FIELDS_MAX`].
    pub const fn tag(self, field: u8) -> Option<u8> {
        if field >= FIELD_END {
            return None;
        }
        Some(field.wrapping_shl(FIELD_SHIFT) | self.code())
    }
}

/// One argument of a record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arg<'a> {
    /// The index of its field in the callsite's fields.
    pub field: u8,
    /// Its value.
    pub value: Value<'a>,
}

/// The value of an argument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Value<'a> {
    /// An unsigned integer.
    U64(u64),
    /// A signed integer.
    I64(i64),
    /// A floating-point number.
    F64(f64),
    /// True or false.
    Bool(bool),
    /// Text.
    Str(&'a str),
    /// Bytes.
    Bytes(&'a [u8]),
}

/// Shows a value as text: numbers and bools as Rust writes them, text as it is, bytes as `0x` and hex.
impl core::fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::U64(n) => write!(f, "{n}"),
            Self::I64(n) => write!(f, "{n}"),
            Self::F64(x) => write!(f, "{x}"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Str(text) => f.write_str(text),
            Self::Bytes(bytes) => {
                f.write_str("0x")?;
                bytes.iter().try_for_each(|b| write!(f, "{b:02x}"))
            }
        }
    }
}

/// Why a record's arguments did not read back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgsError {
    /// A tag names a kind of value no [`ValueKind`] has.
    UnknownKind {
        /// The tag as read.
        tag: u8,
    },
    /// The bytes end inside an argument.
    Truncated,
    /// A text argument is not UTF-8.
    NotUtf8(core::str::Utf8Error),
}

impl core::fmt::Display for ArgsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::UnknownKind { tag } => write!(f, "the tag {tag:#04x} names no kind of value"),
            Self::Truncated => f.write_str("the arguments end inside an argument"),
            Self::NotUtf8(_) => f.write_str("a text argument is not UTF-8"),
        }
    }
}

impl core::error::Error for ArgsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::NotUtf8(cause) => Some(cause),
            Self::UnknownKind { .. } | Self::Truncated => None,
        }
    }
}

/// The arguments of a record, in the order they were set.
///
/// An argument that does not read back yields its error and ends the iteration.
#[derive(Clone, Default)]
pub struct Args<'a> {
    rest: &'a [u8],
}

/// Shows how many bytes are left, not the bytes: they may hold a secret value.
impl core::fmt::Debug for Args<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Args").field("rest", &self.rest.len()).finish()
    }
}

impl<'a> Args<'a> {
    /// The arguments encoded in `encoded`.
    pub const fn new(encoded: &'a [u8]) -> Self {
        Self { rest: encoded }
    }

    /// The encoded arguments not read yet: all of them before the first [`Iterator::next`].
    pub const fn encoded(&self) -> &'a [u8] {
        self.rest
    }

    fn read(&mut self) -> Result<Arg<'a>, ArgsError> {
        let [tag] = *take::<1>(&mut self.rest)?;
        let kind = ValueKind::from_code(tag & KIND_MASK).ok_or(ArgsError::UnknownKind { tag })?;
        Ok(Arg {
            field: tag.wrapping_shr(FIELD_SHIFT),
            value: read_value(kind, &mut self.rest)?,
        })
    }
}

/// The value of `kind` at the start of `input`, taken off it.
fn read_value<'a>(kind: ValueKind, input: &mut &'a [u8]) -> Result<Value<'a>, ArgsError> {
    Ok(match kind {
        ValueKind::U64 => Value::U64(u64::from_le_bytes(*take(input)?)),
        ValueKind::I64 => Value::I64(i64::from_le_bytes(*take(input)?)),
        ValueKind::F64 => Value::F64(f64::from_le_bytes(*take(input)?)),
        ValueKind::Bool => Value::Bool(take::<1>(input)? != &[0]),
        ValueKind::Str => Value::Str(take_short(input).and_then(text)?),
        ValueKind::Bytes => Value::Bytes(take_short(input)?),
        ValueKind::LongStr => Value::Str(take_long(input).and_then(text)?),
    })
}

fn take<'a, const N: usize>(input: &mut &'a [u8]) -> Result<&'a [u8; N], ArgsError> {
    let (head, rest) = input.split_first_chunk::<N>().ok_or(ArgsError::Truncated)?;
    *input = rest;
    Ok(head)
}

/// Text or bytes behind a 1-byte length.
fn take_short<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], ArgsError> {
    let len = u8::from_le_bytes(*take(input)?);
    take_slice(input, u16::from(len))
}

/// Text behind a 2-byte length.
fn take_long<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], ArgsError> {
    let len = u16::from_le_bytes(*take(input)?);
    take_slice(input, len)
}

fn text(bytes: &[u8]) -> Result<&str, ArgsError> {
    core::str::from_utf8(bytes).map_err(ArgsError::NotUtf8)
}

fn take_slice<'a>(input: &mut &'a [u8], len: u16) -> Result<&'a [u8], ArgsError> {
    let (head, rest) = input.split_at_checked(usize::from(len)).ok_or(ArgsError::Truncated)?;
    *input = rest;
    Ok(head)
}

impl<'a> Iterator for Args<'a> {
    type Item = Result<Arg<'a>, ArgsError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rest.is_empty() {
            return None;
        }
        let arg = self.read();
        if arg.is_err() {
            self.rest = &[];
        }
        Some(arg)
    }
}
