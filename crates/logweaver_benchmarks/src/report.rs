//! The report of a bench: one line per measurement, with its limit and whether it was kept.

use std::process::ExitCode;

use exact_units::{Bytes, Count, Micros, Nanos, Rounding, units};

use crate::latency::{Latency, Ns, Picos};
use crate::tally::{Buffer, Drains};

/// Spans measured with marking on, and what became of their records.
#[derive(Clone, Copy, Debug)]
pub struct Spans {
    /// The time of one span.
    pub latency: Latency,
    /// Records made, the untimed first batch of each thread included.
    pub made: Count<units::Record, u64>,
    /// Records the drain thread handed on.
    pub handed: Count<units::Record, u64>,
    /// Records dropped on a full buffer while measuring.
    pub dropped: Count<units::Record, u64>,
    /// What the drains found; the default when the measurement drained on its own thread.
    pub drains: Drains,
    /// What a buffer holds of the measured calls; `None` when it was not filled.
    pub buffer: Option<Buffer>,
}

/// A time in whole µs, to the nearest, as the report shows the drain's.
fn micros(time: Nanos<u64>) -> Micros<u64> {
    time.to_saturating(Rounding::NearestEven)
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

/// The lines of measured spans: their time, and their records, each of which must be handed on or dropped on a full
/// buffer.
pub fn spans(what: &str, measured: Spans, limit: Picos) -> [Line; 2] {
    [
        timed(what.to_owned(), measured.latency, limit),
        records_lost(what, &measured),
    ]
}

/// The line of the records of measured spans.
///
/// Kept when each record made was handed on or counted as dropped, and every drop was on a full buffer. A buffer
/// fills only when the drain is away longer than it holds: on a loaded host, its thread may wait past its period.
/// The line shows how long the drain was away at most and how fast the calls fill a buffer.
pub fn records_lost(what: &str, measured: &Spans) -> Line {
    let made = measured.made.get();
    let dropped = measured.dropped.get();
    let lost = made.saturating_sub(measured.handed.get());
    let counted = measured.handed.get().checked_add(dropped) == Some(made);
    let full = match (measured.drains.full, measured.buffer) {
        _ if dropped == 0 => true,
        (Some(full), Some(buffer)) => full.dropped.get() == dropped && full.held_min.get() >= buffer.full_min.get(),
        _ => false,
    };
    let drops = match (dropped, full) {
        (0, _) => "0 dropped".to_owned(),
        (_, true) => format!("{dropped} dropped on full buffers"),
        (_, false) => format!("{dropped} dropped, not on full buffers"),
    };
    let away = if measured.drains.drains == 0 {
        String::new()
    } else {
        format!("; drain away {} at most", micros(measured.drains.away_max))
    };
    let fills = measured
        .buffer
        .map(|buffer| format!(", a buffer fills in {}", micros(buffer.fills_in)))
        .unwrap_or_default();
    let text = format!("{lost} of {made} ({drops}){away}{fills}");
    Line {
        what: format!("{what}: records lost"),
        measured: text,
        limit: "0 unless full".to_owned(),
        kept: counted && full,
    }
}

/// Clock reads a span takes: its start and its end.
const CLOCK_READS_A_SPAN: u64 = 2;

/// The lines of measured spans whose limit is net of the clock reads a span takes.
///
/// The raw median, the clock read and the net median are all printed; the verdict is on the net median.
pub fn spans_net(what: &str, measured: Spans, limit: Picos, clock: Option<Picos>) -> Vec<Line> {
    let Some(clock) = clock else {
        return vec![missing(format!("{what}: clock read"))];
    };
    let spent = clock.get().saturating_mul(CLOCK_READS_A_SPAN);
    let [_, lost] = spans(what, measured, limit);
    vec![
        Line {
            what: format!("{what}: raw"),
            measured: format!("p50 {}", Ns(measured.latency.p50)),
            limit: String::new(),
            kept: true,
        },
        Line {
            what: format!("{what}: clock read"),
            measured: format!("{} each, {} for {CLOCK_READS_A_SPAN}", Ns(clock), Ns(Picos::new(spent))),
            limit: String::new(),
            kept: true,
        },
        timed(format!("{what}: net of the clock"), net(measured.latency, clock), limit),
        lost,
    ]
}

/// `latency` less the clock reads a span takes, each `clock`.
fn net(latency: Latency, clock: Picos) -> Latency {
    let spent = clock.get().saturating_mul(CLOCK_READS_A_SPAN);
    let less = |at: Picos| Picos::new(at.get().saturating_sub(spent));
    Latency {
        p50: less(latency.p50),
        p99: less(latency.p99),
        p999: less(latency.p999),
    }
}

/// A line of the time of spans with no limit: a floor to compare with.
///
/// Raw for a stack that reads no clock; given the `clock` read of a stack that records marks, also net of the reads a
/// span takes.
pub fn floor(what: String, latency: Latency, clock: Option<Picos>) -> Line {
    let measured = match clock {
        None => format!(
            "raw p50 {}  p99 {}  p99.9 {}",
            Ns(latency.p50),
            Ns(latency.p99),
            Ns(latency.p999)
        ),
        Some(clock) => {
            let net = net(latency, clock);
            format!(
                "raw p50 {}  net p50 {}  p99 {}  p99.9 {}",
                Ns(latency.p50),
                Ns(net.p50),
                Ns(net.p99),
                Ns(net.p999)
            )
        }
    };
    Line {
        what,
        measured,
        limit: String::new(),
        kept: true,
    }
}

/// A line of a frame's marks as a share of the `frame` period, kept when the median is within `limit`.
pub fn frame_share(what: &str, latency: Latency, frame: Picos, limit: Picos) -> Line {
    let ten_thousandths = latency
        .p50
        .get()
        .saturating_mul(1_000_000)
        .checked_div(frame.get())
        .unwrap_or(u64::MAX);
    Line {
        what: format!("{what}: share of a frame of {}", Ns(frame)),
        measured: format!(
            "{}.{:04} % (p50 {}  p99 {}  p99.9 {})",
            ten_thousandths / 10_000,
            ten_thousandths % 10_000,
            Ns(latency.p50),
            Ns(latency.p99),
            Ns(latency.p999)
        ),
        limit: format!("{} (1 %)", Ns(limit)),
        kept: latency.p50 <= limit,
    }
}

/// A line of the bytes held per record, kept when they are within `limit`.
pub fn bytes_per_record(what: String, held: Bytes<u64>, records: Count<units::Record, u64>, limit: Bytes<u64>) -> Line {
    let hundredths = held.get().saturating_mul(100).checked_div(records.get());
    Line {
        what,
        measured: hundredths.map_or_else(
            || "no records".to_owned(),
            |h| format!("{}.{:02} bytes a record", h / 100, h % 100),
        ),
        limit: format!("{} bytes", limit.get()),
        kept: hundredths.is_some() && held.get() <= limit.get().saturating_mul(records.get()),
    }
}

/// A line of the bytes a run adds to its project, kept when they are within `limit`.
pub fn added(what: String, bytes: Bytes<u64>, limit: Bytes<u64>) -> Line {
    Line {
        what,
        measured: format!("{} bytes", bytes.get()),
        limit: format!("{} bytes", limit.get()),
        kept: bytes <= limit,
    }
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

/// The report of a bench titled `title`, and its exit code: a failure when a limit was missed or the bench failed.
pub fn render(title: &str, measured: std::io::Result<Vec<Line>>) -> (String, ExitCode) {
    let lines = measured.unwrap_or_else(|error| {
        vec![Line {
            what: "the bench".to_owned(),
            measured: error.to_string(),
            limit: String::new(),
            kept: false,
        }]
    });
    let width = lines.iter().map(|l| l.what.len()).max().unwrap_or(0);
    let rows = lines.iter().map(|line| {
        let verdict = if line.kept { "kept" } else { "MISSED" };
        format!(
            "  {:width$}  {:44}  limit {:>9}  {verdict}\n",
            line.what, line.measured, line.limit
        )
    });
    let text = format!("{title}\n{}", rows.collect::<String>());
    let code = if lines.iter().all(|l| l.kept) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    };
    (text, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(p50: Picos) -> Spans {
        Spans {
            latency: Latency {
                p50,
                p99: p50,
                p999: p50,
            },
            made: Count::new(10),
            handed: Count::new(10),
            dropped: Count::new(0),
            drains: Drains::default(),
            buffer: None,
        }
    }

    #[test]
    fn the_verdict_is_net_of_two_clock_reads() {
        let clock = Some(Picos::new(30_000));
        let net = spans_net("span", measured(Picos::new(150_000)), Picos::new(100_000), clock);
        assert!(net.iter().all(|l| l.kept), "150 ns less 60 ns is within 100 ns");
        let over = spans_net("span", measured(Picos::new(170_000)), Picos::new(100_000), clock);
        assert!(over.iter().any(|l| !l.kept), "170 ns less 60 ns is over 100 ns");
    }

    #[test]
    fn no_clock_read_misses() {
        let lines = spans_net("span", measured(Picos::new(1_000)), Picos::new(100_000), None);
        assert!(
            lines.iter().all(|l| !l.kept),
            "a span without a clock read is not measured"
        );
    }
}
