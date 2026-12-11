//! The report of a bench: one line per measurement, with its limit and whether it was kept.

use exact_units::{Count, units};

use crate::latency::{Latency, Ns, Picos};

/// Spans measured with marking on, and what became of their records.
#[derive(Clone, Copy, Debug)]
pub struct Spans {
    /// The time of one span.
    pub latency: Latency,
    /// Spans made, the untimed first batch of each thread included.
    pub made: Count<units::Record, u64>,
    /// Records the drain thread handed on.
    pub handed: Count<units::Record, u64>,
    /// Records dropped on a full buffer while measuring.
    pub dropped: Count<units::Record, u64>,
}

/// One line of the report: what was measured and whether it kept its limit.
pub struct Line {
    /// What was measured.
    pub what: String,
    /// What the measurement gave.
    pub measured: String,
    /// Its limit; empty when it has none.
    pub limit: String,
    /// Whether the limit was kept.
    pub kept: bool,
}

/// A line of a time, kept when its median is within `limit`.
pub fn timed(what: String, latency: Latency, limit: Picos) -> Line {
    Line {
        what,
        measured: format!(
            "p50 {}  p99 {}  p99.9 {}",
            Ns(latency.p50),
            Ns(latency.p99),
            Ns(latency.p999)
        ),
        limit: Ns(limit).to_string(),
        kept: latency.p50 <= limit,
    }
}

/// The lines of measured spans: their time, and the records lost, which must be none.
pub fn spans(what: &str, measured: Spans, limit: Picos) -> [Line; 2] {
    let lost = measured.made.get().saturating_sub(measured.handed.get());
    [
        timed(what.to_owned(), measured.latency, limit),
        Line {
            what: format!("{what}: records lost"),
            measured: format!("{lost} of {} ({} dropped)", measured.made.get(), measured.dropped.get()),
            limit: "0".to_owned(),
            kept: lost == 0 && measured.dropped.get() == 0,
        },
    ]
}

/// A line of a measurement that gave nothing: missed.
pub fn missing(what: String) -> Line {
    Line {
        what,
        measured: "not measured".to_owned(),
        limit: String::new(),
        kept: false,
    }
}

/// A line of allocations, kept when there were none.
pub fn allocations(what: String, allocated: Option<Count<units::Item, u64>>) -> Line {
    match allocated {
        Some(allocated) => Line {
            what,
            measured: allocated.get().to_string(),
            limit: "0".to_owned(),
            kept: allocated.get() == 0,
        },
        None => Line {
            what,
            measured: "allocations are not counted".to_owned(),
            limit: "0".to_owned(),
            kept: false,
        },
    }
}
