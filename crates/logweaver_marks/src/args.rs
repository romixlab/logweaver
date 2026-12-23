//! A mark's arguments: written into the guard while the mark is open, read back by a drain.
//!
//! Each argument is a tag byte, the field's index in its upper 5 bits and the value's kind in its lower 3, then the
//! value: 8 bytes little-endian for a number, 1 for a bool, a 1-byte length and the bytes for text and bytes, a 2-byte
//! length for the long text of a warn or error mark. A record
//! of `logweaver_core` saves them as they are, and its `Args` reads them back here too.

use exact_units::Bytes;
use logweaver_core::ValueKind;

use std::borrow::Cow;
use std::sync::Mutex;

use crate::counts::count_args_lost;
use crate::sync::lock;

pub use logweaver_core::{Arg, Value};

/// Bytes of arguments one mark carries, a warn or error mark's aside; text or bytes past it are cut to fit, another
/// argument past it is lost, and either is counted ([`crate::Counts::args_lost`]).
pub const ARGS_MAX: Bytes<u8> = Bytes::new(128);

/// Bytes of arguments a warn or error mark carries, other than an async span.
///
/// Past [`ARGS_MAX`], they move to a heap buffer, on that cold path only. An error's whole chain of causes fits.
pub const ARGS_WIDE_MAX: Bytes<u16> = Bytes::new(8 << 10);

/// Bytes of arguments a guard holds in place.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const ARGS_LEN: usize = ARGS_MAX.get() as usize;

/// Bytes of arguments a warn or error mark holds once spilled.
#[expect(
    clippy::as_conversions,
    reason = "a u16 widens to usize, and `usize::from` is not const"
)]
const WIDE_LEN: usize = ARGS_WIDE_MAX.get() as usize;

/// What ends text cut to fit: the ellipsis.
const CUT: &str = "\u{2026}";

/// Warn and error marks with spilled arguments open at once at most; past it, another keeps [`ARGS_MAX`] bytes.
const SPILLS_MAX: u16 = 256;

/// Flag: an argument was cut, did not fit or named a field past [`crate::FIELDS_MAX`].
const LOST: u8 = 1;
/// Flag: the mark may spill into [`ARGS_WIDE_MAX`] bytes: a warn or error mark's, other than an async span's, and one
/// that asked for it ([`crate::InstantMark::long_args`]).
const WIDE: u8 = 2;
/// Flag: the arguments are in a buffer of [`SPILLS`], whose slot the first two bytes in place hold.
const SPILLED: u8 = 4;

/// The heap buffers of spilled arguments, by slot, for the cold path only.
// spirit-level: allow(static-interior-mutability) guards of every thread spill here: a guard that owned a heap buffer would grow, and only a warn or error mark past its room takes the lock
static SPILLS: Mutex<Spills> = Mutex::new(Spills {
    bufs: Vec::new(),
    free: Vec::new(),
});

/// Buffers that hold up to [`ARGS_WIDE_MAX`] bytes each, up to [`SPILLS_MAX`]; a freed one is kept, emptied, for the
/// next spill.
struct Spills {
    bufs: Vec<Vec<u8>>,
    free: Vec<u16>,
}

impl Spills {
    /// A free slot; `None` when [`SPILLS_MAX`] are taken.
    fn take(&mut self) -> Option<u16> {
        if let Some(slot) = self.free.pop() {
            return Some(slot);
        }
        let slot = u16::try_from(self.bufs.len()).ok().filter(|&n| n < SPILLS_MAX)?;
        self.bufs.push(Vec::new());
        Some(slot)
    }

    /// The buffer of `slot`.
    fn buf(&mut self, slot: u16) -> &mut Vec<u8> {
        #[expect(
            clippy::expect_used,
            reason = "a slot is only ever one `take` gave, and a buffer is never removed"
        )]
        self.bufs
            .get_mut(usize::from(slot))
            .expect("a slot names a buffer taken and never removed")
    }
}

/// The arguments of an open mark, held in its guard.
///
/// They are written in place, into [`ARGS_MAX`] bytes, so the guard stays small. A warn or error mark whose arguments
/// outgrow them moves them into a heap buffer of up to [`ARGS_WIDE_MAX`] bytes, and keeps its slot in their place: a lock
/// and a copy, on that cold path only. The guard gives the buffer back as the mark ends ([`ArgBuf::free`]): it has no
/// `Drop` of its own, which would slow every guard. Text or bytes longer than the room left are cut to fit; text ends
/// with [`CUT`].
pub(crate) struct ArgBuf {
    /// Bytes in place; a spilled buffer keeps its own length.
    len: u8,
    /// [`LOST`], [`WIDE`] and [`SPILLED`].
    flags: u8,
    encoded: [u8; ARGS_LEN],
}

/// Shows the length, not the bytes: they may hold a secret value.
impl std::fmt::Debug for ArgBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArgBuf")
            .field("len", &self.len)
            .field("flags", &self.flags)
            .finish_non_exhaustive()
    }
}

impl ArgBuf {
    /// Arguments of a mark; `wide` for a warn or error mark's, which may spill.
    pub(crate) const fn new(wide: bool) -> Self {
        Self {
            len: 0,
            flags: if wide { WIDE } else { 0 },
            encoded: [0; ARGS_LEN],
        }
    }

    /// Lets the arguments spill, whatever the mark's level.
    pub(crate) const fn widen(&mut self) {
        self.flags |= WIDE;
    }

    /// The encoded arguments, unless they spilled.
    #[inline]
    pub(crate) fn in_place(&self) -> Option<&[u8]> {
        (self.flags & SPILLED == 0).then(|| self.encoded.get(..usize::from(self.len)).unwrap_or(&self.encoded))
    }

    /// A copy of the spilled arguments, made under the lock.
    #[cold]
    pub(crate) fn spilled(&self) -> Vec<u8> {
        lock(&SPILLS).buf(self.slot()).clone()
    }

    /// The encoded arguments: in place, or a copy of the spilled ones.
    pub(crate) fn encoded(&self) -> Cow<'_, [u8]> {
        self.in_place()
            .map_or_else(|| Cow::Owned(self.spilled()), Cow::Borrowed)
    }

    /// The arguments as an async span's listing holds them.
    pub(crate) fn listed(&self) -> Listed {
        debug_assert!(self.flags & WIDE == 0, "an async span's arguments never spill");
        Listed {
            len: self.len,
            lost: self.lost(),
            encoded: self.encoded,
        }
    }

    /// Whether an argument was cut or lost.
    pub(crate) const fn lost(&self) -> bool {
        self.flags & LOST != 0
    }

    /// The slot of [`SPILLS`] its spilled arguments are in.
    fn slot(&self) -> u16 {
        let [a, b, ..] = self.encoded;
        u16::from_le_bytes([a, b])
    }

    /// Whether it may spill: a warn or error mark's.
    pub(crate) const fn is_wide(&self) -> bool {
        self.flags & WIDE != 0
    }

    /// Counts an argument cut or left out.
    #[cold]
    fn lose(&mut self) {
        self.flags |= LOST;
        count_args_lost();
    }

    /// Appends argument `field` of `kind`, a number or a bool; lost when it does not fit.
    #[inline]
    pub(crate) fn put(&mut self, field: u8, kind: ValueKind, value: &[u8]) {
        if !self.try_put(field, kind, None, value) {
            self.lose();
        }
    }

    /// Appends the tag of `field` and `kind`, the length `len` (text and bytes) and `value`; false, with nothing
    /// written, when it does not fit.
    #[inline]
    fn try_put(&mut self, field: u8, kind: ValueKind, len: Option<u8>, value: &[u8]) -> bool {
        if self.flags & SPILLED == 0 && write(&mut self.encoded, &mut self.len, field, kind, len, value) {
            return true;
        }
        self.flags & WIDE != 0 && self.put_spilled(field, kind, len, value)
    }

    /// Appends to the heap buffer of a warn or error mark, taken on the first call by moving the arguments there;
    /// false when it does not fit there either or every buffer is taken.
    #[cold]
    fn put_spilled(&mut self, field: u8, kind: ValueKind, len: Option<u8>, value: &[u8]) -> bool {
        let len = len.map(u8::to_le_bytes);
        let len = len.as_ref().map_or(&[][..], |l| &l[..]);
        kind.tag(field)
            .is_some_and(|tag| self.append_spilled(&[&[tag], len, value]))
    }

    /// Appends one argument made of `parts` to the heap buffer, whole or not at all, as [`Self::put_spilled`] says.
    fn append_spilled(&mut self, parts: &[&[u8]]) -> bool {
        let mut spills = lock(&SPILLS);
        let spilled = self.flags & SPILLED != 0;
        let used = if spilled {
            spills.buf(self.slot()).len()
        } else {
            usize::from(self.len)
        };
        let need = parts.iter().map(|p| p.len()).fold(used, usize::saturating_add);
        if need > WIDE_LEN {
            return false;
        }
        let slot = if spilled {
            self.slot()
        } else {
            let Some(slot) = spills.take() else {
                return false;
            };
            let held = self.encoded.get(..used).unwrap_or(&self.encoded);
            spills.buf(slot).extend_from_slice(held);
            let [a, b, ..] = &mut self.encoded;
            [*a, *b] = slot.to_le_bytes();
            self.flags |= SPILLED;
            slot
        };
        let buf = spills.buf(slot);
        for part in parts {
            buf.extend_from_slice(part);
        }
        true
    }

    /// Gives its heap buffer back, if it took one: the guard of a mark that may spill calls it as the mark ends.
    #[inline]
    pub(crate) fn free(&mut self) {
        if self.flags & SPILLED != 0 {
            self.unspill();
        }
    }

    /// Gives its heap buffer back.
    #[cold]
    fn unspill(&mut self) {
        let slot = self.slot();
        let mut spills = lock(&SPILLS);
        spills.buf(slot).clear();
        spills.free.push(slot);
        drop(spills);
        self.flags &= !SPILLED;
    }

    /// Bytes of a value of text or bytes that fit in place after its tag and 1-byte length.
    fn value_room(&self) -> usize {
        if self.flags & SPILLED != 0 {
            return 0;
        }
        ARGS_LEN.saturating_sub(usize::from(self.len)).saturating_sub(2)
    }

    /// Bytes of a value of `kind` that fit in the heap buffer after its tag and length; 0 for a mark that may not
    /// spill.
    fn wide_room(&self, kind: ValueKind) -> usize {
        if !self.is_wide() {
            return 0;
        }
        let head = match kind {
            ValueKind::LongStr => size_of::<(u8, [u8; 2])>(),
            _ => size_of::<(u8, u8)>(),
        };
        let used = if self.flags & SPILLED == 0 {
            usize::from(self.len)
        } else {
            lock(&SPILLS).buf(self.slot()).len()
        };
        WIDE_LEN.saturating_sub(used).saturating_sub(head)
    }

    /// Appends text or bytes of `kind` whole when its length fits a byte and the room is left; whether it did.
    #[inline]
    fn put_slice(&mut self, field: u8, kind: ValueKind, value: &[u8]) -> bool {
        u8::try_from(value.len()).is_ok_and(|len| self.try_put(field, kind, Some(len), value))
    }

    /// Appends text that [`Self::put_slice`] did not take: whole or cut to the heap buffer of a warn or error mark;
    /// else, or with every buffer taken, cut to the room in place. A cut ends with [`CUT`] and is counted.
    #[cold]
    fn put_long(&mut self, field: u8, value: &str) {
        let Some(tag) = ValueKind::LongStr.tag(field) else {
            self.lose();
            return;
        };
        let room = self.wide_room(ValueKind::LongStr);
        if let Some((kept, end)) = cut_text(value, room)
            && let Ok(len) = u16::try_from(kept.len().saturating_add(end.len()))
            && self.append_spilled(&[&[tag], &len.to_le_bytes(), kept.as_bytes(), end.as_bytes()])
        {
            if kept.len() != value.len() {
                self.lose();
            }
            return;
        }
        if let Some((kept, end)) = cut_text(value, self.value_room()) {
            self.put_joined(field, ValueKind::Str, kept.as_bytes(), end.as_bytes());
        }
        self.lose();
    }

    /// Appends bytes that [`Self::put_slice`] did not take, cut to the room left and to a 1-byte length; counted.
    #[cold]
    fn put_cut_bytes(&mut self, field: u8, value: &[u8]) {
        let longest = usize::from(u8::MAX);
        for room in [self.wide_room(ValueKind::Bytes).min(longest), self.value_room()] {
            let kept = value.get(..room.min(value.len())).unwrap_or(value);
            if !kept.is_empty() && self.put_slice(field, ValueKind::Bytes, kept) {
                break;
            }
        }
        self.lose();
    }

    /// Appends `kept` and `end` as one value in place.
    fn put_joined(&mut self, field: u8, kind: ValueKind, kept: &[u8], end: &[u8]) {
        let mut joined = [0; ARGS_LEN];
        let len = kept.len().saturating_add(end.len());
        let Some((head, tail)) = joined.get_mut(..len).and_then(|j| j.split_at_mut_checked(kept.len())) else {
            return;
        };
        head.copy_from_slice(kept);
        tail.copy_from_slice(end);
        self.put_slice(field, kind, joined.get(..len).unwrap_or_default());
    }

    #[inline]
    pub(crate) fn u64(&mut self, field: u8, value: u64) {
        self.put(field, ValueKind::U64, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn i64(&mut self, field: u8, value: i64) {
        self.put(field, ValueKind::I64, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn f64(&mut self, field: u8, value: f64) {
        self.put(field, ValueKind::F64, &value.to_le_bytes());
    }

    #[inline]
    pub(crate) fn bool(&mut self, field: u8, value: bool) {
        self.put(field, ValueKind::Bool, &[u8::from(value)]);
    }

    /// Text, whole when it fits: past a 1-byte length or the room in place, a warn or error mark keeps it as
    /// [`ValueKind::LongStr`]. Else it is cut on a character boundary and ended with [`CUT`].
    #[inline]
    pub(crate) fn str(&mut self, field: u8, value: &str) {
        if !self.put_slice(field, ValueKind::Str, value.as_bytes()) {
            self.put_long(field, value);
        }
    }

    /// Bytes, cut to the room left or to 255 when longer.
    #[inline]
    pub(crate) fn bytes(&mut self, field: u8, value: &[u8]) {
        if !self.put_slice(field, ValueKind::Bytes, value) {
            self.put_cut_bytes(field, value);
        }
    }
}

/// `value` as its part that fits in `room` bytes and what ends it: whole with nothing, or cut on a character boundary
/// with [`CUT`]; `None` when not even [`CUT`] fits.
fn cut_text(value: &str, room: usize) -> Option<(&str, &'static str)> {
    if value.len() <= room {
        return Some((value, ""));
    }
    let keep = value.floor_char_boundary(room.checked_sub(CUT.len())?);
    Some((value.get(..keep)?, CUT))
}

/// The arguments an async span was opened with, as its listing holds them: in place, never spilled.
#[derive(Clone, Copy)]
pub(crate) struct Listed {
    len: u8,
    lost: bool,
    encoded: [u8; ARGS_LEN],
}

/// Shows the length, not the bytes: they may hold a secret value.
impl std::fmt::Debug for Listed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listed")
            .field("len", &self.len)
            .field("lost", &self.lost)
            .finish_non_exhaustive()
    }
}

impl Listed {
    /// The encoded arguments.
    pub(crate) fn encoded(&self) -> &[u8] {
        self.encoded.get(..usize::from(self.len)).unwrap_or(&self.encoded)
    }

    /// Whether an argument was cut or lost.
    pub(crate) const fn lost(&self) -> bool {
        self.lost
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

/// Appends to `buf`, whose first `len` bytes are set, the tag of `field` and `kind`, the length `value_len` (text and
/// bytes) and `value`; false, with nothing written, when it does not fit.
#[inline]
fn write(buf: &mut [u8], len: &mut u8, field: u8, kind: ValueKind, value_len: Option<u8>, value: &[u8]) -> bool {
    let Some(tag_byte) = kind.tag(field) else {
        return false;
    };
    let start = usize::from(*len);
    let len_bytes = value_len.map(u8::to_le_bytes);
    let len_bytes = len_bytes.as_ref().map_or(&[][..], |b| &b[..]);
    let Some(end) = start
        .checked_add(1)
        .and_then(|n| n.checked_add(len_bytes.len()))
        .and_then(|n| n.checked_add(value.len()))
    else {
        return false;
    };
    let (Some(slot), Ok(new_len)) = (buf.get_mut(start..end), u8::try_from(end)) else {
        return false;
    };
    let Some((tag, rest)) = slot.split_first_mut() else {
        return false;
    };
    *tag = tag_byte;
    let (len_slot, value_slot) = rest.split_at_mut(len_bytes.len());
    len_slot.copy_from_slice(len_bytes);
    value_slot.copy_from_slice(value);
    *len = new_len;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callsite::FIELDS_MAX;

    /// The encoded arguments of `buf`.
    fn bytes(buf: &ArgBuf) -> Vec<u8> {
        buf.encoded().to_vec()
    }

    /// Whether `buf`'s arguments are on the heap.
    fn spilled(buf: &ArgBuf) -> bool {
        buf.flags & SPILLED != 0
    }

    #[test]
    fn encoded_gives_the_buffer_as_written() {
        let mut buf = ArgBuf::new(false);
        buf.u64(0, 7);
        buf.bool(1, true);
        let encoded = bytes(&buf);
        let args = Args::new(&encoded);
        assert_eq!(args.encoded(), encoded, "the bytes a writer saves");
        assert_eq!(args.count(), 2, "two arguments in them");
    }

    #[test]
    fn every_kind_round_trips() {
        let mut buf = ArgBuf::new(false);
        buf.u64(0, u64::MAX);
        buf.i64(1, -5);
        buf.f64(2, 0.25);
        buf.bool(3, true);
        buf.str(4, "lane 3");
        buf.bytes(31, &[1, 2, 3]);
        assert!(!buf.lost(), "everything fits");
        let encoded = bytes(&buf);
        let got: Vec<Arg<'_>> = Args::new(&encoded).collect();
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
        let mut buf = ArgBuf::new(false);
        buf.u64(FIELDS_MAX, 1);
        assert!(buf.lost(), "a field past FIELDS_MAX is lost");
        assert!(bytes(&buf).is_empty(), "and leaves nothing");

        let mut buf = ArgBuf::new(false);
        for i in 0..ARGS_LEN {
            buf.bool(0, i % 2 == 0);
        }
        assert!(buf.lost(), "past ARGS_MAX bytes is lost");
        assert_eq!(bytes(&buf).len(), ARGS_LEN, "the buffer is full to the byte");
    }

    /// The values of `encoded`.
    fn values(encoded: &[u8]) -> Vec<Value<'_>> {
        Args::new(encoded).map(|a| a.value).collect()
    }

    #[test]
    fn text_past_the_room_is_cut_to_fit_and_counted() {
        let mut buf = ArgBuf::new(false);
        buf.u64(0, 9);
        // four-byte characters: 114 bytes are left after the number, the tags and the mark, 28 characters
        let long = "\u{20000}".repeat(ARGS_LEN);
        buf.str(1, &long);
        assert!(buf.lost(), "a cut is counted");
        let cut = format!("{}{CUT}", "\u{20000}".repeat(28));
        let encoded = bytes(&buf);
        assert_eq!(
            values(&encoded),
            [Value::U64(9), Value::Str(&cut)],
            "the text's start, marked"
        );
        assert_eq!(encoded.len(), ARGS_LEN - 2, "the room full but for a broken character");

        let mut buf = ArgBuf::new(false);
        buf.bytes(0, &[7; 300]);
        assert!(buf.lost(), "bytes past the room are cut and counted");
        assert_eq!(
            values(&bytes(&buf)),
            [Value::Bytes(&[7; ARGS_LEN - 2])],
            "cut to the room, with no mark"
        );
    }

    #[test]
    fn a_warn_or_error_mark_spills_to_its_wider_room() {
        let mut buf = ArgBuf::new(true);
        buf.u64(0, 1);
        let why = "w".repeat(200);
        buf.str(1, &why);
        assert!(!buf.lost(), "it fits the wider room whole");
        assert!(spilled(&buf), "on the heap");
        assert_eq!(
            values(&bytes(&buf)),
            [Value::U64(1), Value::Str(&why)],
            "the arguments before the spill are kept"
        );

        let cause = "\u{e9}".repeat(1000);
        buf.str(2, &cause);
        assert!(!buf.lost(), "text past a 1-byte length is kept whole");
        assert_eq!(
            values(&bytes(&buf)),
            [Value::U64(1), Value::Str(&why), Value::Str(&cause)],
            "and reads back as text"
        );

        buf.str(3, &"w".repeat(WIDE_LEN));
        assert!(buf.lost(), "past the wider room it is cut");
        let encoded = bytes(&buf);
        assert_eq!(encoded.len(), WIDE_LEN, "to the byte");
        let got = values(&encoded);
        assert!(matches!(got.last(), Some(Value::Str(s)) if s.ends_with(CUT)), "{got:?}");

        let mut buf = ArgBuf::new(true);
        buf.str(0, "short");
        assert!(!spilled(&buf), "arguments that fit in place take no heap buffer");
    }

    #[test]
    fn with_every_heap_buffer_taken_a_warning_cuts_to_the_room_in_place() {
        let why = "w".repeat(200);
        let mut held = Vec::new();
        let in_place = loop {
            let mut buf = ArgBuf::new(true);
            buf.str(0, &why);
            if !spilled(&buf) {
                break buf;
            }
            held.push(buf);
            assert!(held.len() <= usize::from(SPILLS_MAX), "the buffers end at SPILLS_MAX");
        };
        assert!(in_place.lost(), "the cut is counted");
        let encoded = bytes(&in_place);
        let cut = format!("{}{CUT}", "w".repeat(ARGS_LEN - 2 - CUT.len()));
        assert_eq!(values(&encoded), [Value::Str(&cut)], "cut to the room in place");

        for mut buf in held {
            buf.free();
        }
        let mut buf = ArgBuf::new(true);
        buf.str(0, &why);
        assert!(spilled(&buf), "a freed buffer is taken again");
    }

    #[test]
    fn no_room_for_the_cut_mark_loses_the_text() {
        let mut buf = ArgBuf::new(false);
        // a bool takes 2 bytes: 4 are left, too few for a tag, a length and the mark
        let full = ARGS_LEN / 2 - 2;
        for _ in 0..full {
            buf.bool(0, true);
        }
        buf.str(1, "abcdef");
        assert!(buf.lost(), "it is counted");
        assert_eq!(bytes(&buf).len(), 2 * full, "no tag of text that holds nothing");
    }
}
