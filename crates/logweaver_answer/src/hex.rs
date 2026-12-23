//! Trace and span ids as hex text in JSON.

use logweaver_core::{SpanId, TraceId};
use serde::Serializer;

fn text(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, b| {
        // Writing to a String does not fail
        let _written = write!(text, "{b:02x}");
        text
    })
}

fn text_or_null<S: Serializer>(text: Option<String>, s: S) -> Result<S::Ok, S::Error> {
    match text {
        Some(text) => s.serialize_some(&text),
        None => s.serialize_none(),
    }
}

/// An id of a trace or a span.
pub(crate) trait Id {
    /// Its bytes, the first first.
    fn bytes(&self) -> &[u8];
}

impl Id for TraceId {
    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Id for SpanId {
    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

/// An id in hex, `null` for none.
#[expect(clippy::ref_option, reason = "serde passes a reference to the field")]
pub(crate) fn id<I: Id, S: Serializer>(id: &Option<I>, s: S) -> Result<S::Ok, S::Error> {
    text_or_null(id.as_ref().map(|id| text(id.bytes())), s)
}

/// A level by its name in capitals.
pub(crate) fn level<S: Serializer>(level: &logweaver_core::Level, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(level.as_str())
}

/// A level by its name in capitals, `null` for none.
#[expect(clippy::ref_option, reason = "serde passes a reference to the field")]
pub(crate) fn level_opt<S: Serializer>(level: &Option<logweaver_core::Level>, s: S) -> Result<S::Ok, S::Error> {
    text_or_null(level.map(|level| level.as_str().to_owned()), s)
}
