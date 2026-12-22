//! Text formatted on the stack for a mark's argument: for bridges whose values come as `Debug` or `Display`.

use std::error::Error;
use std::fmt::{self, Write as _};

use exact_units::Bytes;

use crate::args::ARGS_WIDE_MAX;
use crate::kind;
use crate::mark::{FieldValue, Marker};

/// Bytes of one formatted value's text at most; past it, the text is cut.
pub const TEXT_MAX: Bytes<u8> = Bytes::new(120);

/// [`TEXT_MAX`] in bytes of memory.
#[expect(
    clippy::as_conversions,
    reason = "a u8 widens to usize, and `usize::from` is not const"
)]
const TEXT_LEN: usize = TEXT_MAX.get() as usize;

/// A value formatted on the stack, cut at [`TEXT_MAX`] bytes on a character boundary.
///
/// ```
/// use logweaver_marks::Text;
///
/// let text = Text::format(format_args!("read {} bytes", 4096));
/// assert_eq!(text.as_str(), "read 4096 bytes");
/// assert!(!text.is_cut());
/// ```
pub struct Text {
    buf: [u8; TEXT_LEN],
    len: usize,
    cut: bool,
}

impl Text {
    /// No text.
    const EMPTY: Self = Self {
        buf: [0; TEXT_LEN],
        len: 0,
        cut: false,
    };

    /// `args` formatted, cut at [`TEXT_MAX`] bytes.
    pub fn format(args: fmt::Arguments<'_>) -> Self {
        let mut text = Self::EMPTY;
        // A full buffer stops the formatting with an error; what fits is kept.
        let _cut = text.write_fmt(args);
        text
    }

    /// The text, whole characters only.
    pub fn as_str(&self) -> &str {
        let written = self.buf.get(..self.len).unwrap_or_default();
        // Only whole characters are copied in.
        str::from_utf8(written).unwrap_or_default()
    }

    /// Whether the formatted value was longer than [`TEXT_MAX`] bytes and is cut.
    pub const fn is_cut(&self) -> bool {
        self.cut
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Text")
            .field("text", &self.as_str())
            .field("cut", &self.cut)
            .finish_non_exhaustive()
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

/// A value formatted for a warn or error mark: on the stack while it fits [`TEXT_MAX`] bytes, on the heap past it, cut
/// at [`ARGS_WIDE_MAX`] bytes on a character boundary.
pub(crate) struct LongText {
    head: Text,
    /// The whole text once it outgrew `head`; empty before.
    whole: String,
    cut: bool,
}

impl LongText {
    /// `args` formatted, cut at [`ARGS_WIDE_MAX`] bytes.
    pub(crate) fn format(args: fmt::Arguments<'_>) -> Self {
        let mut text = Self {
            head: Text::EMPTY,
            whole: String::new(),
            cut: false,
        };
        // A full buffer stops the formatting with an error; what fits is kept.
        let _cut = text.write_fmt(args);
        text
    }

    /// The text, whole characters only.
    pub(crate) fn as_str(&self) -> &str {
        if self.whole.is_empty() {
            self.head.as_str()
        } else {
            &self.whole
        }
    }

    /// Whether the formatted value was longer than [`ARGS_WIDE_MAX`] bytes and is cut.
    pub(crate) const fn is_cut(&self) -> bool {
        self.cut
    }
}

impl fmt::Write for LongText {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.whole.is_empty() {
            if self.head.len.saturating_add(s.len()) <= TEXT_LEN {
                return self.head.write_str(s);
            }
            self.whole.push_str(self.head.as_str());
        }
        let room = usize::from(ARGS_WIDE_MAX.get()).saturating_sub(self.whole.len());
        let (fits, rest) = s.split_at(s.floor_char_boundary(room.min(s.len())));
        self.whole.push_str(fits);
        if rest.is_empty() {
            Ok(())
        } else {
            self.cut = true;
            Err(fmt::Error)
        }
    }
}

/// An error with everything that caused it, as text: `the turn failed: the login's token ended: 401`.
///
/// A field takes it as its value. In a warn or error mark the chain is kept up to [`ARGS_WIDE_MAX`] bytes.
///
/// ```
/// use logweaver_marks::Causes;
///
/// let failed = std::fs::read("/no/such/file").unwrap_err();
/// logweaver_marks::error!("the settings were not read", cause: str = Causes(&failed));
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Causes<'e>(pub &'e (dyn Error + 'e));

impl fmt::Display for Causes<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)?;
        let mut next = self.0.source();
        while let Some(cause) = next {
            write!(f, ": {cause}")?;
            next = cause.source();
        }
        Ok(())
    }
}

impl FieldValue<kind::Str> for Causes<'_> {
    fn set(&self, marker: &mut Marker, field: u8) {
        marker.text(field, format_args!("{self}"));
    }
}

impl FieldValue<kind::Any> for Causes<'_> {
    fn set(&self, marker: &mut Marker, field: u8) {
        FieldValue::<kind::Str>::set(self, marker, field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_on_a_character_boundary() {
        let long = "é".repeat(usize::from(TEXT_MAX.get()));
        let text = Text::format(format_args!("{long}"));
        assert!(text.is_cut(), "a text past TEXT_MAX is cut");
        assert!(
            text.as_str().len() <= usize::from(TEXT_MAX.get()),
            "at most TEXT_MAX bytes are kept"
        );
        assert!(
            text.as_str().chars().all(|c| c == 'é'),
            "only whole characters are kept"
        );
    }

    #[test]
    fn long_text_keeps_what_a_short_one_cuts() {
        for len in [0, TEXT_LEN - 1, TEXT_LEN, TEXT_LEN + 1, 4000] {
            let value = "é".repeat(len);
            let text = LongText::format(format_args!("{}{value}", "x"));
            assert_eq!(text.as_str(), format!("x{value}"), "{len} characters whole");
            assert!(!text.is_cut(), "{len} characters are not cut");
        }
        let text = LongText::format(format_args!("{}", "é".repeat(5000)));
        assert!(text.is_cut(), "past ARGS_WIDE_MAX it is cut");
        assert_eq!(text.as_str().len(), usize::from(ARGS_WIDE_MAX.get()), "to the byte");
    }

    #[test]
    fn causes_names_the_whole_chain() {
        #[derive(Debug)]
        struct Turn(std::fmt::Error);
        impl fmt::Display for Turn {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("the turn failed")
            }
        }
        impl Error for Turn {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(&self.0)
            }
        }
        let turn = Turn(fmt::Error);
        assert_eq!(
            Causes(&turn).to_string(),
            format!("the turn failed: {}", fmt::Error),
            "each cause after the error it caused"
        );
    }

    #[test]
    fn text_that_fits_is_whole() {
        let text = Text::format(format_args!("{}-{}", "a", 7));
        assert_eq!(text.as_str(), "a-7", "the text is formatted whole");
        assert!(!text.is_cut(), "a short text is not cut");
    }
}
