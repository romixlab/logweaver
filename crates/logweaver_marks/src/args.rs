//! A mark's arguments: written into the guard while the mark is open, read back by a drain.
//!
//! Each argument is a tag byte, the field's index in its upper 5 bits and the value's kind in its lower 3, then the
//! value: 8 bytes little-endian for a number, 1 for a bool, a 1-byte length and the bytes for text and bytes. The
//! layout lives only in memory between a mark and the drain; a writer saves the arguments in its own format.

use crate::{ARGS_MAX, FIELDS_MAX, drain::count_args_lost};

/// Bytes of arguments a guard holds.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const ARGS_LEN: usize = ARGS_MAX.get() as usize;

const U64: u8 = 0;
const I64: u8 = 1;
const F64: u8 = 2;
const BOOL: u8 = 3;
const STR: u8 = 4;
const RAW: u8 = 5;

/// How far a tag's field index is shifted past its kind.
const FIELD_SHIFT: u32 = 3;
const KIND_MASK: u8 = 0b111;

/// One argument of a recorded mark.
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

/// The arguments of an open mark, held in its guard.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ArgBuf {
    len: u8,
    /// An argument did not fit or named a field past [`FIELDS_MAX`].
    lost: bool,
    encoded: [u8; ARGS_LEN],
}

impl ArgBuf {
    pub(crate) const fn new() -> Self {
        Self {
            len: 0,
            lost: false,
            encoded: [0; ARGS_LEN],
        }
    }

    /// The encoded arguments.
    pub(crate) fn encoded(&self) -> &[u8] {
        let (set, _room) = self
            .encoded
            .split_at_checked(usize::from(self.len))
            .unwrap_or((&self.encoded, &[]));
        debug_assert!(usize::from(self.len) <= ARGS_LEN, "the length never passes the buffer");
        set
    }

    /// Whether an argument was lost.
    pub(crate) const fn lost(&self) -> bool {
        self.lost
    }

    /// Appends argument `field` of `kind`: `len` (text and bytes) then `value`.
    #[inline]
    pub(crate) fn put(&mut self, field: u8, kind: u8, len: Option<u8>, value: &[u8]) {
        if !self.try_put(field, kind, len, value) {
            self.lost = true;
            count_args_lost();
        }
    }

    fn try_put(&mut self, field: u8, kind: u8, len: Option<u8>, value: &[u8]) -> bool {
        if field >= FIELDS_MAX {
            return false;
        }
        let start = usize::from(self.len);
        let len_bytes = len.map(u8::to_le_bytes);
        let len_bytes = len_bytes.as_ref().map_or(&[][..], |b| &b[..]);
        let Some(end) = start
            .checked_add(1)
            .and_then(|n| n.checked_add(len_bytes.len()))
            .and_then(|n| n.checked_add(value.len()))
        else {
            return false;
        };
        let (Some(slot), Ok(new_len)) = (self.encoded.get_mut(start..end), u8::try_from(end)) else {
            return false;
        };
        let Some((tag, rest)) = slot.split_first_mut() else {
            return false;
        };
        *tag = field.wrapping_shl(FIELD_SHIFT) | kind;
        let (len_slot, value_slot) = rest.split_at_mut(len_bytes.len());
        len_slot.copy_from_slice(len_bytes);
        value_slot.copy_from_slice(value);
        self.len = new_len;
        true
    }

    /// Appends text or bytes of `kind`; lost when longer than [`ARGS_MAX`].
    #[inline]
    fn put_slice(&mut self, field: u8, kind: u8, value: &[u8]) {
        match u8::try_from(value.len()) {
            Ok(len) => self.put(field, kind, Some(len), value),
            Err(_too_long) => {
                self.lost = true;
                count_args_lost();
            }
        }
    }

    #[inline]
    pub(crate) fn u64(&mut self, field: u8, value: u64) {
        self.put(field, U64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn i64(&mut self, field: u8, value: i64) {
        self.put(field, I64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn f64(&mut self, field: u8, value: f64) {
        self.put(field, F64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn bool(&mut self, field: u8, value: bool) {
        self.put(field, BOOL, None, &[u8::from(value)]);
    }

    #[inline]
    pub(crate) fn str(&mut self, field: u8, value: &str) {
        self.put_slice(field, STR, value.as_bytes());
    }

    #[inline]
    pub(crate) fn bytes(&mut self, field: u8, value: &[u8]) {
        self.put_slice(field, RAW, value);
    }
}

/// The arguments of a recorded mark, in the order they were set.
#[derive(Clone, Debug, Default)]
pub struct Args<'a> {
    rest: &'a [u8],
}

impl<'a> Args<'a> {
    pub(crate) const fn new(encoded: &'a [u8]) -> Self {
        Self { rest: encoded }
    }
}

fn take<'a, const N: usize>(input: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (head, rest) = input.split_first_chunk::<N>()?;
    *input = rest;
    Some(head)
}

fn take_slice<'a>(input: &mut &'a [u8]) -> Option<&'a [u8]> {
    let [len] = *take::<1>(input)?;
    let (head, rest) = input.split_at_checked(usize::from(len))?;
    *input = rest;
    Some(head)
}

/// Reads a value of `kind` off the front of `input`.
fn value<'a>(kind: u8, input: &mut &'a [u8]) -> Option<Value<'a>> {
    Some(match kind {
        U64 => Value::U64(u64::from_le_bytes(*take(input)?)),
        I64 => Value::I64(i64::from_le_bytes(*take(input)?)),
        F64 => Value::F64(f64::from_le_bytes(*take(input)?)),
        BOOL => Value::Bool(take::<1>(input)? != &[0]),
        STR => Value::Str(str::from_utf8(take_slice(input)?).ok()?),
        RAW => Value::Bytes(take_slice(input)?),
        _ => return None,
    })
}

impl<'a> Iterator for Args<'a> {
    type Item = Arg<'a>;

    fn next(&mut self) -> Option<Arg<'a>> {
        let [tag] = *take::<1>(&mut self.rest)?;
        let field = tag.wrapping_shr(FIELD_SHIFT);
        let value = value(tag & KIND_MASK, &mut self.rest)?;
        Some(Arg { field, value })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips() {
        let mut buf = ArgBuf::new();
        buf.u64(0, u64::MAX);
        buf.i64(1, -5);
        buf.f64(2, 0.25);
        buf.bool(3, true);
        buf.str(4, "lane 3");
        buf.bytes(31, &[1, 2, 3]);
        assert!(!buf.lost(), "everything fits");
        let got: Vec<Arg<'_>> = Args::new(buf.encoded()).collect();
        let want = [
            Arg {
                field: 0,
                value: Value::U64(u64::MAX),
            },
            Arg {
                field: 1,
                value: Value::I64(-5),
            },
            Arg {
                field: 2,
                value: Value::F64(0.25),
            },
            Arg {
                field: 3,
                value: Value::Bool(true),
            },
            Arg {
                field: 4,
                value: Value::Str("lane 3"),
            },
            Arg {
                field: 31,
                value: Value::Bytes(&[1, 2, 3]),
            },
        ];
        assert_eq!(got, want, "the arguments as set");
    }

    #[test]
    fn what_does_not_fit_is_lost() {
        let mut buf = ArgBuf::new();
        buf.u64(FIELDS_MAX, 1);
        assert!(buf.lost(), "a field past FIELDS_MAX is lost");
        assert!(buf.encoded().is_empty(), "and leaves nothing");

        let mut buf = ArgBuf::new();
        let long = "x".repeat(ARGS_LEN);
        buf.u64(0, 9);
        buf.str(1, &long);
        assert!(buf.lost(), "text longer than the room left is lost");
        let got: Vec<Arg<'_>> = Args::new(buf.encoded()).collect();
        assert_eq!(
            got,
            [Arg {
                field: 0,
                value: Value::U64(9)
            }],
            "the argument before it stays"
        );

        let mut buf = ArgBuf::new();
        for i in 0..ARGS_LEN {
            buf.bool(0, i % 2 == 0);
        }
        assert!(buf.lost(), "past ARGS_MAX bytes is lost");
        assert_eq!(buf.encoded().len(), ARGS_LEN, "the buffer is full to the byte");
    }
}
