//! Text formatted on the stack for a mark's argument: for bridges whose values come as `Debug` or `Display`.

use std::fmt::{self, Write as _};

use exact_units::Bytes;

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
    /// `args` formatted, cut at [`TEXT_MAX`] bytes.
    pub fn format(args: fmt::Arguments<'_>) -> Self {
        let mut text = Self {
            buf: [0; TEXT_LEN],
            len: 0,
            cut: false,
        };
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
    fn text_that_fits_is_whole() {
        let text = Text::format(format_args!("{}-{}", "a", 7));
        assert_eq!(text.as_str(), "a-7", "the text is formatted whole");
        assert!(!text.is_cut(), "a short text is not cut");
    }
}
