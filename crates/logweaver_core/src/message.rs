//! A callsite's message read back: text with fields' names in braces, put together with a record's arguments.
//!
//! A message is `"read {bytes} bytes"`: a placeholder names a field and has no position or format, and `{{` and
//! `}}` write a brace. The macros refuse any other message, so a malformed one comes only from outside; it reads back
//! as text from its first unmatched brace on.

/// A piece of a message: text as written, or the name of the field whose value goes there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    /// Text, written as it is.
    Text(&'a str),
    /// The name of a field, written in braces in the message.
    Field(&'a str),
}

/// The pieces of `message`, in order, without copying it.
///
/// ```
/// use logweaver_core::{Piece, pieces};
///
/// let read: Vec<Piece<'_>> = pieces("read {bytes} bytes {{raw}}").collect();
/// assert_eq!(
///     read,
///     [Piece::Text("read "), Piece::Field("bytes"), Piece::Text(" bytes "), Piece::Text("{"), Piece::Text("raw"),
///      Piece::Text("}")]
/// );
/// ```
pub fn pieces(message: &str) -> Pieces<'_> {
    Pieces { rest: message }
}

/// The pieces of a message, as [`pieces`] reads them.
#[derive(Clone, Debug)]
pub struct Pieces<'a> {
    rest: &'a str,
}

impl<'a> Iterator for Pieces<'a> {
    type Item = Piece<'a>;

    fn next(&mut self) -> Option<Piece<'a>> {
        let rest = self.rest;
        let Some(brace) = rest.find(['{', '}']) else {
            self.rest = "";
            return (!rest.is_empty()).then_some(Piece::Text(rest));
        };
        if brace > 0 {
            let (text, after) = rest.split_at(brace);
            self.rest = after;
            return Some(Piece::Text(text));
        }
        // a doubled brace writes one
        if let Some(after) = rest.strip_prefix("{{").or_else(|| rest.strip_prefix("}}")) {
            self.rest = after;
            return Some(Piece::Text(rest.get(..1).unwrap_or_default()));
        }
        let field = rest
            .strip_prefix('{')
            .and_then(|inside| inside.split_once('}'))
            .filter(|(name, _)| !name.contains('{'));
        if let Some((name, after)) = field {
            self.rest = after;
            Some(Piece::Field(name))
        } else {
            self.rest = "";
            Some(Piece::Text(rest))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Piece, pieces};

    fn read(message: &str) -> Vec<Piece<'_>> {
        pieces(message).collect()
    }

    #[test]
    fn text_and_fields_in_order() {
        assert_eq!(read(""), []);
        assert_eq!(read("plain"), [Piece::Text("plain")]);
        assert_eq!(
            read("{a}{b} and {a}"),
            [
                Piece::Field("a"),
                Piece::Field("b"),
                Piece::Text(" and "),
                Piece::Field("a")
            ]
        );
    }

    #[test]
    fn doubled_braces_are_text() {
        assert_eq!(
            read("{{x}} }}"),
            [
                Piece::Text("{"),
                Piece::Text("x"),
                Piece::Text("}"),
                Piece::Text(" "),
                Piece::Text("}")
            ]
        );
    }

    #[test]
    fn an_unmatched_brace_leaves_the_rest_as_text() {
        assert_eq!(read("a {b"), [Piece::Text("a "), Piece::Text("{b")]);
        assert_eq!(read("a } b"), [Piece::Text("a "), Piece::Text("} b")]);
        assert_eq!(read("{a{b}"), [Piece::Text("{a{b}")]);
    }
}
