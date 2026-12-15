//! Trace ids of spans: W3C trace context, the trace a span names as saved, the span ids of a run's marks, and the
//! `traceparent` text that carries a context in an HTTP header or an environment variable.
//!
//! A span's id is its mark's id ([`MarkId::to_bits`]) XOR the process's key ([`SpanIds`]): it takes no room in a
//! record, and a reader that holds the run's key turns it back into the mark. The spans that start a trace in a
//! process, or continue one from another thread or process, save their trace ([`SpanTrace`]); the spans nested in
//! them on their thread, and those they caused, belong to it.

use core::fmt;

use shrink_wrap::prelude::*;
pub use ww_trace_context::{SpanId, TraceContext, TraceFlags, TraceId};

use crate::MarkId;

/// The trace a span names, saved on it: the span starts the trace in its process, or continues it from the span of
/// another thread or process that handed on its context.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Clone, Copy, Debug, PartialEq, Eq, Hash))]
pub struct SpanTrace {
    /// The trace it belongs to.
    pub trace_id: TraceId,
    /// The span it continues, which handed on the context; `None` for a trace that starts at it.
    pub parent: Option<SpanId>,
    /// The trace's flags, as the context it continues carried them.
    pub flags: TraceFlags,
}

impl SpanTrace {
    /// The context a span of this trace with id `span` hands on.
    pub const fn context(&self, span: SpanId) -> TraceContext {
        TraceContext {
            trace_id: self.trace_id,
            parent_id: span,
            flags: self.flags,
        }
    }
}

/// How the marks of a process give their span ids, saved once on each piece of its run.
///
/// The span id of mark `m` is `m.to_bits() ^ key`. One process has one key, picked at random when it starts, so the
/// span ids of two processes differ although their mark ids repeat.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Clone, Copy, Debug, PartialEq, Eq, Hash))]
pub struct SpanIds {
    /// What the packed mark id is XORed with.
    pub key: u64,
}

impl SpanIds {
    /// The span id of `mark`; `None` when its id does not pack ([`MarkId::to_bits`]) or gives the invalid id 0.
    pub fn span_id(self, mark: MarkId) -> Option<SpanId> {
        let id = mark.to_bits()? ^ self.key;
        (id != 0).then(|| SpanId(id.to_be_bytes()))
    }

    /// The mark whose span id is `span`; `None` when no mark of this process can have it.
    pub fn mark_id(self, span: SpanId) -> Option<MarkId> {
        MarkId::from_bits(u64::from_be_bytes(span.0) ^ self.key)
    }
}

/// The name of the HTTP header that carries a trace context as [`TraceParent`] text.
pub const TRACEPARENT_HEADER: &str = "traceparent";

/// The environment variable that hands a trace context to a child process as [`TraceParent`] text.
pub const TRACEPARENT_ENV: &str = "TRACEPARENT";

/// The length of [`TraceParent`] text of version 00.
const TRACEPARENT_LEN: usize = 55;

/// A trace context as W3C `traceparent` text, version 00: `00-<trace id>-<parent id>-<flags>` in lowercase hex.
///
/// ```
/// use logweaver_core::{TraceContext, TraceFlags, TraceId, SpanId, TraceParent, parse_traceparent};
///
/// let context = TraceContext {
///     trace_id: TraceId([0x4b; 16]),
///     parent_id: SpanId([0x0f; 8]),
///     flags: TraceFlags::SAMPLED,
/// };
/// let text = TraceParent(context).to_string();
/// assert_eq!(text, "00-4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b4b-0f0f0f0f0f0f0f0f-01");
/// assert_eq!(parse_traceparent(&text), Ok(context));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceParent(pub TraceContext);

impl fmt::Display for TraceParent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self(context) = self;
        f.write_str("00-")?;
        for b in context.trace_id.0 {
            write!(f, "{b:02x}")?;
        }
        f.write_str("-")?;
        for b in context.parent_id.0 {
            write!(f, "{b:02x}")?;
        }
        write!(f, "-{:02x}", context.flags.0)
    }
}

/// Why `traceparent` text was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceParentError {
    /// Shorter than the 55 characters of version 00, or longer for version 00.
    Length,
    /// Version `ff`, which W3C forbids.
    Version,
    /// A dash missing between the parts, or after the parts of a later version.
    Dash,
    /// A part is not lowercase hex.
    Hex,
    /// The trace id or the parent id is all zeros.
    Zero,
}

impl fmt::Display for TraceParentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Length => "traceparent is not 55 characters, or longer than 55 for version 00",
            Self::Version => "traceparent has version ff",
            Self::Dash => "traceparent lacks a dash between its parts",
            Self::Hex => "traceparent has a part that is not lowercase hex",
            Self::Zero => "traceparent has an id of all zeros",
        })
    }
}

impl core::error::Error for TraceParentError {}

/// The trace context in `traceparent` text, as W3C asks a receiver to read it.
///
/// Version 00 is 55 characters. A later version is read by its first 55 characters when a dash or the end follows
/// them; version `ff` is refused. An id of all zeros is refused. The flags are kept as sent.
pub fn parse_traceparent(text: &str) -> Result<TraceContext, TraceParentError> {
    let text = text.as_bytes();
    let (head, rest) = text.split_at_checked(TRACEPARENT_LEN).ok_or(TraceParentError::Length)?;
    let mut version = [0_u8; 1];
    let mut trace_id = [0_u8; 16];
    let mut parent_id = [0_u8; 8];
    let mut flags = [0_u8; 1];
    let mut at = head;
    for (i, part) in [&mut version[..], &mut trace_id, &mut parent_id, &mut flags]
        .into_iter()
        .enumerate()
    {
        if i > 0 {
            let (&dash, after) = at.split_first().ok_or(TraceParentError::Length)?;
            if dash != b'-' {
                return Err(TraceParentError::Dash);
            }
            at = after;
        }
        let (digits, after) = at
            .split_at_checked(part.len().saturating_mul(2))
            .ok_or(TraceParentError::Length)?;
        hex(digits, part)?;
        at = after;
    }
    match (version, rest.first()) {
        ([0xff], _) => return Err(TraceParentError::Version),
        ([0], Some(_)) => return Err(TraceParentError::Length),
        (_, Some(&next)) if next != b'-' => return Err(TraceParentError::Dash),
        _ => {}
    }
    if trace_id == [0; 16] || parent_id == [0; 8] {
        return Err(TraceParentError::Zero);
    }
    Ok(TraceContext {
        trace_id: TraceId(trace_id),
        parent_id: SpanId(parent_id),
        flags: TraceFlags(flags[0]),
    })
}

/// Decodes lowercase hex `digits` into `out`, two digits a byte.
fn hex(digits: &[u8], out: &mut [u8]) -> Result<(), TraceParentError> {
    for (&[high, low], byte) in digits.as_chunks::<2>().0.iter().zip(out) {
        let (Some(high), Some(low)) = (nibble(high), nibble(low)) else {
            return Err(TraceParentError::Hex);
        };
        *byte = high << 4 | low;
    }
    Ok(())
}

/// The value of one lowercase hex digit.
const fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit.wrapping_sub(b'0')),
        b'a'..=b'f' => Some(digit.wrapping_sub(b'a').wrapping_add(10)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Seq;

    use super::*;
    use crate::ThreadId;

    const W3C_EXAMPLE: &str = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";

    #[test]
    fn the_w3c_example_reads_and_writes_back() {
        let context = parse_traceparent(W3C_EXAMPLE).unwrap();
        assert_eq!(context.trace_id.0[0], 0x4b);
        assert_eq!(context.parent_id.0, [0x00, 0xf0, 0x67, 0xaa, 0x0b, 0xa9, 0x02, 0xb7]);
        assert!(context.flags.is_sampled());
        assert_eq!(TraceParent(context).to_string(), W3C_EXAMPLE);
    }

    #[test]
    fn a_later_version_reads_by_its_first_part() {
        let later = W3C_EXAMPLE.replacen("00", "01", 1);
        assert!(parse_traceparent(&later).is_ok());
        assert!(parse_traceparent(&format!("{later}-more")).is_ok());
        assert_eq!(parse_traceparent(&format!("{later}more")), Err(TraceParentError::Dash));
    }

    #[test]
    fn refused_text_names_why() {
        let refused = [
            (&W3C_EXAMPLE[..54], TraceParentError::Length),
            (&format!("{W3C_EXAMPLE}-more"), TraceParentError::Length),
            (&W3C_EXAMPLE.replacen("00", "ff", 1), TraceParentError::Version),
            (&W3C_EXAMPLE.replacen('-', "_", 1), TraceParentError::Dash),
            (&W3C_EXAMPLE.to_uppercase(), TraceParentError::Hex),
            (
                &W3C_EXAMPLE.replace("4bf92f3577b34da6a3ce929d0e0e4736", &"0".repeat(32)),
                TraceParentError::Zero,
            ),
            (
                &W3C_EXAMPLE.replace("00f067aa0ba902b7", &"0".repeat(16)),
                TraceParentError::Zero,
            ),
        ];
        for (text, why) in refused {
            assert_eq!(parse_traceparent(text), Err(why), "{text}");
        }
    }

    #[test]
    fn a_span_id_turns_back_into_its_mark() {
        let ids = SpanIds {
            key: 0x0123_4567_89ab_cdef,
        };
        let mark = MarkId {
            thread: ThreadId::new(3).unwrap(),
            seq: Seq::new(41),
        };
        let span = ids.span_id(mark).unwrap();
        assert_eq!(ids.mark_id(span), Some(mark));
        let other = SpanIds { key: 7 };
        assert_ne!(
            other.span_id(mark),
            Some(span),
            "another process's key gives another id"
        );
    }

    #[test]
    fn a_span_id_of_zero_is_none() {
        let mark = MarkId {
            thread: ThreadId::new(1).unwrap(),
            seq: Seq::new(5),
        };
        let ids = SpanIds {
            key: mark.to_bits().unwrap(),
        };
        assert_eq!(ids.span_id(mark), None);
    }
}
