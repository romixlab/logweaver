//! Message templates: text with fields' names in braces, checked at compile time and put together when read.

/// Why a message is refused.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// A placeholder is not a field's name: `{}`, `{0}`, `{x:?}`.
    NotAName(String),
    /// A `{` without its `}`.
    Unclosed,
    /// A `}` without its `{`; `}}` writes one.
    Unopened,
}

impl Refused {
    /// The error shown at the message.
    pub(crate) fn describe(&self) -> String {
        match self {
            Self::NotAName(inside) => format!(
                "`{{{inside}}}` is not a field's name: a placeholder names a field, `{{bytes}}`; \
                 the record is put together when it is read, so there is no position or format"
            ),
            Self::Unclosed => "a `{` without its `}`; `{{` writes a brace".to_owned(),
            Self::Unopened => "a `}` without its `{`; `}}` writes a brace".to_owned(),
        }
    }
}

/// The names of the fields `message` places, each once, in the order they first appear.
pub(crate) fn placeholders(message: &str) -> Result<Vec<String>, Refused> {
    let mut names: Vec<String> = Vec::new();
    let mut chars = message.chars();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.as_str().starts_with('{') => {
                chars.next();
            }
            '{' => {
                let (inside, rest) = chars.as_str().split_once('}').ok_or(Refused::Unclosed)?;
                if !is_name(inside) {
                    return Err(Refused::NotAName(inside.to_owned()));
                }
                if !names.iter().any(|n| n == inside) {
                    names.push(inside.to_owned());
                }
                chars = rest.chars();
            }
            '}' if chars.as_str().starts_with('}') => {
                chars.next();
            }
            '}' => return Err(Refused::Unopened),
            _ => {}
        }
    }
    Ok(names)
}

/// Whether `s` is a Rust identifier of ASCII letters, digits and underscores, not starting with a digit.
pub(crate) fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|first| first == '_' || first.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
        && s != "_"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_names_in_order() {
        assert_eq!(
            placeholders("read {bytes} of {piece}, {bytes} again"),
            Ok(vec!["bytes".to_owned(), "piece".to_owned()]),
            "each name once, in order"
        );
        assert_eq!(placeholders("plain"), Ok(vec![]), "no placeholder");
        assert_eq!(
            placeholders("{{literal}} {_x1}}}"),
            Ok(vec!["_x1".to_owned()]),
            "doubled braces are text"
        );
    }

    #[test]
    fn what_is_not_a_name_is_refused() {
        for (message, refused) in [
            ("{}", Refused::NotAName(String::new())),
            ("{0}", Refused::NotAName("0".to_owned())),
            ("{x:?}", Refused::NotAName("x:?".to_owned())),
            ("{_}", Refused::NotAName("_".to_owned())),
            ("{ x }", Refused::NotAName(" x ".to_owned())),
            ("open {x", Refused::Unclosed),
            ("close x}", Refused::Unopened),
        ] {
            assert_eq!(placeholders(message), Err(refused), "{message}");
        }
    }
}
