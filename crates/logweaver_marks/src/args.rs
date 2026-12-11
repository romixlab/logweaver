//! A mark's arguments: written into the guard while the mark is open, read back by a drain.
//!
//! Each argument is a tag byte, the field's index in its upper 5 bits and the value's kind in its lower 3, then the
//! value: 8 bytes little-endian for a number, 1 for a bool, a 1-byte length and the bytes for text and bytes. A record
//! of `logweaver_core` saves them as they are, and its `Args` reads them back here too.

use logweaver_core::ValueKind;

use crate::{ARGS_MAX, drain::count_args_lost};

pub use logweaver_core::{Arg, Value};

/// Bytes of arguments a guard holds.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const ARGS_LEN: usize = ARGS_MAX.get() as usize;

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
    pub(crate) fn put(&mut self, field: u8, kind: ValueKind, len: Option<u8>, value: &[u8]) {
        if !self.try_put(field, kind, len, value) {
            self.lost = true;
            count_args_lost();
        }
    }

    fn try_put(&mut self, field: u8, kind: ValueKind, len: Option<u8>, value: &[u8]) -> bool {
        let Some(tag_byte) = kind.tag(field) else {
            return false;
        };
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
        *tag = tag_byte;
        let (len_slot, value_slot) = rest.split_at_mut(len_bytes.len());
        len_slot.copy_from_slice(len_bytes);
        value_slot.copy_from_slice(value);
        self.len = new_len;
        true
    }

    /// Appends text or bytes of `kind`; lost when longer than [`ARGS_MAX`].
    #[inline]
    fn put_slice(&mut self, field: u8, kind: ValueKind, value: &[u8]) {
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
        self.put(field, ValueKind::U64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn i64(&mut self, field: u8, value: i64) {
        self.put(field, ValueKind::I64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn f64(&mut self, field: u8, value: f64) {
        self.put(field, ValueKind::F64, None, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn bool(&mut self, field: u8, value: bool) {
        self.put(field, ValueKind::Bool, None, &[u8::from(value)]);
    }

    #[inline]
    pub(crate) fn str(&mut self, field: u8, value: &str) {
        self.put_slice(field, ValueKind::Str, value.as_bytes());
    }

    #[inline]
    pub(crate) fn bytes(&mut self, field: u8, value: &[u8]) {
        self.put_slice(field, ValueKind::Bytes, value);
    }
}

/// The arguments of a recorded mark, in the order they were set.
#[derive(Clone, Debug, Default)]
pub struct Args<'a>(logweaver_core::Args<'a>);

impl<'a> Args<'a> {
    pub(crate) const fn new(encoded: &'a [u8]) -> Self {
        Self(logweaver_core::Args::new(encoded))
    }

    /// The encoded arguments not read yet, as [`logweaver_core::Args`] reads them: what a writer saves as they are.
    pub const fn encoded(&self) -> &'a [u8] {
        self.0.encoded()
    }
}

impl<'a> Iterator for Args<'a> {
    type Item = Arg<'a>;

    fn next(&mut self) -> Option<Arg<'a>> {
        let arg = self.0.next()?;
        debug_assert!(arg.is_ok(), "ArgBuf writes only arguments that read back: {arg:?}");
        arg.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FIELDS_MAX;

    #[test]
    fn encoded_gives_the_buffer_as_written() {
        let mut buf = ArgBuf::new();
        buf.u64(0, 7);
        buf.bool(1, true);
        let args = Args::new(buf.encoded());
        assert_eq!(args.encoded(), buf.encoded(), "the bytes a writer saves");
        assert_eq!(args.count(), 2, "two arguments in them");
    }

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
