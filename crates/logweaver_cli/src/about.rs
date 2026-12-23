//! The filter of a question from its arguments.

use std::fmt;

use logweaver_answer::{About, FieldIs};
use logweaver_cli_args::AboutArgs;
use logweaver_core::{Level, TraceId};

/// A part of the filter that was not understood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AboutError {
    /// The text is no level.
    Level(String),
    /// The text is no `NAME=VALUE`.
    Field(String),
    /// The text is no trace id.
    Trace(String),
}

impl fmt::Display for AboutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Level(text) => write!(f, "--level {text}: write error, warn, info, debug or trace"),
            Self::Field(text) => write!(f, "--field {text}: write NAME=VALUE"),
            Self::Trace(text) => write!(f, "--id {text}: a trace id has 32 hex digits, not all zero"),
        }
    }
}

impl std::error::Error for AboutError {}

/// Hex digits of a trace id.
const TRACE_DIGITS: usize = 32;

/// What `units`, `args` and `trace` ask about.
pub(crate) fn about(units: &[String], args: &AboutArgs, trace: Option<&str>) -> Result<About, AboutError> {
    Ok(About {
        units: units.to_vec(),
        level: args.level.as_deref().map(level).transpose()?,
        targets: args.target.clone(),
        fields: args.field.iter().map(|text| field(text)).collect::<Result<_, _>>()?,
        text: args.text.clone(),
        trace: trace.map(trace_id).transpose()?,
    })
}

/// The level named `text`, in any case.
fn level(text: &str) -> Result<Level, AboutError> {
    let found = Level::ALL
        .into_iter()
        .find(|level| level.as_str().eq_ignore_ascii_case(text));
    found.ok_or_else(|| AboutError::Level(text.to_owned()))
}

/// The field and value of `NAME=VALUE`: the value may be empty and may hold `=`.
fn field(text: &str) -> Result<FieldIs, AboutError> {
    match text.split_once('=') {
        Some((name, value)) if !name.is_empty() => Ok(FieldIs {
            name: name.to_owned(),
            value: value.to_owned(),
        }),
        _ => Err(AboutError::Field(text.to_owned())),
    }
}

/// The trace id written as `text` in hex.
fn trace_id(text: &str) -> Result<TraceId, AboutError> {
    let hex = text.len() == TRACE_DIGITS && text.bytes().all(|b| b.is_ascii_hexdigit());
    let id = hex.then(|| u128::from_str_radix(text, 16).ok()).flatten();
    match id {
        Some(id) if id != 0 => Ok(TraceId(id.to_be_bytes())),
        _ => Err(AboutError::Trace(text.to_owned())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_ask_about_all() {
        assert_eq!(about(&[], &AboutArgs::default(), None), Ok(About::default()));
    }

    #[test]
    fn every_part_reaches_the_filter() {
        let args = AboutArgs {
            level: Some("Warn".to_owned()),
            target: vec!["store".to_owned()],
            field: vec!["job=42".to_owned(), "query=a=b".to_owned(), "note=".to_owned()],
            text: Some("disk".to_owned()),
        };
        let trace = "4bf92f3577b34da6a3ce929d0e0e4736";
        let about = about(&["backupd".to_owned()], &args, Some(trace)).unwrap();
        assert_eq!(about.units, ["backupd"]);
        assert_eq!(about.level, Some(Level::Warn));
        assert_eq!(about.targets, ["store"]);
        let fields: Vec<_> = about
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.value.as_str()))
            .collect();
        assert_eq!(fields, [("job", "42"), ("query", "a=b"), ("note", "")]);
        assert_eq!(about.text.as_deref(), Some("disk"));
        let id = about.trace.unwrap().0;
        assert_eq!((id[0], id[15]), (0x4b, 0x36));
    }

    #[test]
    fn what_is_not_understood_is_told() {
        for text in ["", "warning", "3"] {
            assert_eq!(level(text), Err(AboutError::Level(text.to_owned())));
        }
        for text in ["", "job", "=42"] {
            assert_eq!(field(text).unwrap_err(), AboutError::Field(text.to_owned()));
        }
        let zero = "0".repeat(32);
        let signed = format!("+{}", "1".repeat(31));
        for text in ["", "4bf9", "xyz", &zero, &signed] {
            assert_eq!(trace_id(text), Err(AboutError::Trace(text.to_owned())));
        }
    }
}
