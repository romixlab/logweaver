//! Field values of `tracing`: onto a mark directly for an event, kept with the span until it is entered for a span.

use std::fmt::{self, Write as _};

use logweaver_marks::{ARGS_MAX, FIELDS_MAX, Marker};
use tracing_core::field::{Field, Visit};

use crate::{TEXT_MAX, count_text_cut};

/// Where field values go: a mark, or a span's kept values.
pub(crate) trait Put {
    fn u64(&mut self, field: u8, value: u64);
    fn i64(&mut self, field: u8, value: i64);
    fn f64(&mut self, field: u8, value: f64);
    fn bool(&mut self, field: u8, value: bool);
    fn str(&mut self, field: u8, value: &str);
    fn bytes(&mut self, field: u8, value: &[u8]);
}

impl Put for Marker {
    fn u64(&mut self, field: u8, value: u64) {
        Self::u64(self, field, value);
    }

    fn i64(&mut self, field: u8, value: i64) {
        Self::i64(self, field, value);
    }

    fn f64(&mut self, field: u8, value: f64) {
        Self::f64(self, field, value);
    }

    fn bool(&mut self, field: u8, value: bool) {
        Self::bool(self, field, value);
    }

    fn str(&mut self, field: u8, value: &str) {
        Self::str(self, field, value);
    }

    fn bytes(&mut self, field: u8, value: &[u8]) {
        Self::bytes(self, field, value);
    }
}

/// Visits `tracing`'s values into a [`Put`].
pub(crate) struct Visitor<'a, P: ?Sized>(pub(crate) &'a mut P);

/// A field's index as a mark's field; past 255, [`FIELDS_MAX`], which the mark leaves out and counts.
fn mark_field(field: &Field) -> u8 {
    u8::try_from(field.index()).unwrap_or(FIELDS_MAX)
}

impl<P: Put + ?Sized> Visit for Visitor<'_, P> {
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.0.u64(mark_field(field), value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.0.i64(mark_field(field), value);
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.0.f64(mark_field(field), value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.0.bool(mark_field(field), value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.str(mark_field(field), value);
    }

    fn record_bytes(&mut self, field: &Field, value: &[u8]) {
        self.0.bytes(mark_field(field), value);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let mut text = Text::new();
        // A full buffer stops the formatting with an error; what fits is kept.
        let _cut = write!(text, "{value:?}");
        if text.cut {
            count_text_cut();
        }
        self.0.str(mark_field(field), text.as_str());
    }
}

/// [`TEXT_MAX`] in bytes of memory.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const TEXT_LEN: usize = TEXT_MAX.get() as usize;

/// A formatted value on the stack, cut at [`TEXT_MAX`] bytes on a character boundary.
struct Text {
    buf: [u8; TEXT_LEN],
    len: usize,
    cut: bool,
}

impl Text {
    const fn new() -> Self {
        Self {
            buf: [0; TEXT_LEN],
            len: 0,
            cut: false,
        }
    }

    fn as_str(&self) -> &str {
        let written = self.buf.get(..self.len).unwrap_or_default();
        // Only whole characters are copied in.
        str::from_utf8(written).unwrap_or_default()
    }
}

impl fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let room = TEXT_LEN.saturating_sub(self.len);
        let fits = s.floor_char_boundary(room.min(s.len()));
        let (head, rest) = s.split_at(fits);
        let end = self.len.saturating_add(head.len());
        if let Some(slot) = self.buf.get_mut(self.len..end) {
            slot.copy_from_slice(head.as_bytes());
            self.len = end;
        }
        if rest.is_empty() {
            Ok(())
        } else {
            self.cut = true;
            Err(fmt::Error)
        }
    }
}

/// Bytes of a span's kept values: twice [`ARGS_MAX`], as an entry here takes one byte more than on a mark, and an
/// entry on a mark takes two bytes at least.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const KEPT_LEN: usize = 2 * ARGS_MAX.get() as usize;

/// Bytes of a word of [`Kept::words`].
const WORD: usize = 8;

/// Words of [`Kept::words`] at most.
pub(crate) const KEPT_WORDS: usize = KEPT_LEN.div_ceil(WORD);

/// The bit of [`Kept::head`] that says values were lost.
const LOST_BIT: u32 = 16;

/// The length of the entries of a [`Kept::head`].
fn len_of(head: u64) -> usize {
    usize::try_from(head & u64::from(u16::MAX)).unwrap_or_default()
}

/// A kept value's kind, the first byte of its entry.
#[derive(Clone, Copy)]
enum Kind {
    U64,
    I64,
    F64,
    Bool,
    Str,
    Bytes,
}

impl Kind {
    const ALL: [Self; 6] = [Self::U64, Self::I64, Self::F64, Self::Bool, Self::Str, Self::Bytes];

    fn of(byte: u8) -> Option<Self> {
        Self::ALL.get(usize::from(byte)).copied()
    }

    const fn byte(self) -> u8 {
        match self {
            Self::U64 => 0,
            Self::I64 => 1,
            Self::F64 => 2,
            Self::Bool => 3,
            Self::Str => 4,
            Self::Bytes => 5,
        }
    }
}

/// A span's values from its creation until it closes, replayed onto each of its marks.
///
/// An entry is its kind, its field and its value: 8 bytes for a number, 1 for a bool, a 1-byte length and the bytes
/// for text and bytes. A mark takes [`ARGS_MAX`] bytes of them and counts the rest lost.
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    len: u16,
    lost: bool,
    buf: [u8; KEPT_LEN],
}

impl Kept {
    /// No values.
    pub(crate) const EMPTY: Self = Self::new();

    pub(crate) const fn new() -> Self {
        Self {
            len: 0,
            lost: false,
            buf: [0; KEPT_LEN],
        }
    }

    /// Appends one entry of `parts`; marks the values lost when it does not fit.
    fn push(&mut self, parts: &[&[u8]]) {
        let start = usize::from(self.len);
        let len = parts.iter().map(|p| p.len()).fold(0_usize, usize::saturating_add);
        let end = start.saturating_add(len);
        let (Some(mut slot), Ok(new_len)) = (self.buf.get_mut(start..end), u16::try_from(end)) else {
            self.lost = true;
            return;
        };
        for part in parts {
            let (head, rest) = slot.split_at_mut(part.len());
            head.copy_from_slice(part);
            slot = rest;
        }
        self.len = new_len;
    }

    fn number(&mut self, kind: Kind, field: u8, value: [u8; 8]) {
        self.push(&[&[kind.byte(), field], &value]);
    }

    fn slice(&mut self, kind: Kind, field: u8, value: &[u8]) {
        match u8::try_from(value.len()) {
            Ok(len) => self.push(&[&[kind.byte(), field, len], value]),
            Err(_too_long) => self.lost = true,
        }
    }

    /// Appends the values of `other` after these.
    pub(crate) fn extend(&mut self, other: &Self) {
        self.push(&[other.entries()]);
        self.lost |= other.lost;
    }

    /// Its head word, as a slot keeps it: the length of its entries, and whether values were lost at bit 16.
    pub(crate) fn head(&self) -> u64 {
        u64::from(self.len) | u64::from(self.lost) << LOST_BIT
    }

    /// Its entries in little-endian words, as a slot keeps them: as many as hold the entries.
    pub(crate) fn words(&self) -> impl Iterator<Item = u64> + '_ {
        self.entries().chunks(WORD).map(|chunk| {
            let mut word = [0_u8; WORD];
            word.iter_mut().zip(chunk).for_each(|(w, b)| *w = *b);
            u64::from_le_bytes(word)
        })
    }

    /// The words of `head` that [`Kept::words`] gives.
    pub(crate) fn words_of(head: u64) -> usize {
        len_of(head).div_ceil(WORD)
    }

    /// The values that [`Kept::head`] and [`Kept::words`] gave.
    pub(crate) fn from_words(head: u64, words: impl Iterator<Item = u64>) -> Self {
        let mut kept = Self::new();
        let len = u16::try_from(len_of(head).min(KEPT_LEN)).unwrap_or_default();
        for (chunk, word) in kept
            .buf
            .chunks_mut(WORD)
            .zip(words)
            .take(Self::words_of(u64::from(len)))
        {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        kept.len = len;
        kept.lost = head >> LOST_BIT & 1 == 1;
        kept
    }

    fn entries(&self) -> &[u8] {
        self.buf.get(..usize::from(self.len)).unwrap_or_default()
    }

    /// Puts every kept value onto `mark`, in the order recorded; values lost here are lost on the mark too.
    pub(crate) fn replay(&self, mark: &mut Marker) {
        let mut rest = self.entries();
        while let Some(next) = replay_one(rest, mark) {
            rest = next;
        }
        debug_assert!(rest.is_empty(), "kept entries read back whole");
        if self.lost {
            // A field past FIELDS_MAX is left out of the mark and counted there, which flags its lost values.
            mark.u64(FIELDS_MAX, 0);
        }
    }
}

/// Puts the first entry of `input` onto `mark` and gives the rest; `None` at the end.
fn replay_one<'a>(input: &'a [u8], mark: &mut Marker) -> Option<&'a [u8]> {
    let (&[kind, field], rest) = input.split_first_chunk::<2>()?;
    let kind = Kind::of(kind)?;
    let (value, rest) = match kind {
        Kind::U64 | Kind::I64 | Kind::F64 => rest.split_at_checked(8)?,
        Kind::Bool => rest.split_at_checked(1)?,
        Kind::Str | Kind::Bytes => {
            let (&len, rest) = rest.split_first()?;
            rest.split_at_checked(usize::from(len))?
        }
    };
    put_one(kind, field, value, mark)?;
    Some(rest)
}

/// Puts one value of `kind`, as [`Kept`] encodes it, onto `mark`; `None` when `value` is not one.
fn put_one(kind: Kind, field: u8, value: &[u8], mark: &mut Marker) -> Option<()> {
    let number = || <[u8; 8]>::try_from(value).ok();
    match kind {
        Kind::U64 => mark.u64(field, u64::from_le_bytes(number()?)),
        Kind::I64 => mark.i64(field, i64::from_le_bytes(number()?)),
        Kind::F64 => mark.f64(field, f64::from_le_bytes(number()?)),
        Kind::Bool => mark.bool(field, value != [0]),
        Kind::Str => mark.str(field, str::from_utf8(value).ok()?),
        Kind::Bytes => mark.bytes(field, value),
    };
    Some(())
}

impl Put for Kept {
    fn u64(&mut self, field: u8, value: u64) {
        self.number(Kind::U64, field, value.to_le_bytes());
    }

    fn i64(&mut self, field: u8, value: i64) {
        self.number(Kind::I64, field, value.to_le_bytes());
    }

    fn f64(&mut self, field: u8, value: f64) {
        self.number(Kind::F64, field, value.to_le_bytes());
    }

    fn bool(&mut self, field: u8, value: bool) {
        self.push(&[&[Kind::Bool.byte(), field, u8::from(value)]]);
    }

    fn str(&mut self, field: u8, value: &str) {
        self.slice(Kind::Str, field, value.as_bytes());
    }

    fn bytes(&mut self, field: u8, value: &[u8]) {
        self.slice(Kind::Bytes, field, value);
    }
}
