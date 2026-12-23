//! Fakes for tests: a source over lines in memory, and lines made in one call.

use std::ops::ControlFlow;

use exact_units::{Count, Nanos};
use logweaver_answer::{About, Field, Gap, Line, Order, Place, RunInfo, Shown, Sight, SourceKind, Utc, Window};
use logweaver_core::{Level, SpanId, TraceId};

use crate::source::{Begin, Each, Scan, Source};

/// A source over lines in memory. It filters by window, unit, level, field and trace, in plain steps of its own, so
/// a test of an answer does not rest on [`crate::filter`].
#[derive(Clone, Debug, Default)]
pub struct FakeSource {
    /// Its lines, in any order.
    pub lines: Vec<Line>,
    /// Its runs.
    pub runs: Vec<RunInfo>,
    /// Where its logs begin.
    pub begins: Vec<Begin>,
    /// What each scan says it could not read.
    pub gaps: Vec<Gap>,
}

impl FakeSource {
    /// A source of `lines`.
    pub fn new(lines: Vec<Line>) -> Self {
        Self {
            lines,
            ..Self::default()
        }
    }
}

fn passes(line: &Line, about: &About) -> bool {
    let unit = about.units.is_empty() || about.units.contains(&line.place.unit);
    let target = about.targets.is_empty() || about.targets.iter().any(|t| line.target.starts_with(t));
    let level = about.level.is_none_or(|max| line.level <= max);
    let fields = about.fields.iter().all(|f| line.field(&f.name) == Some(&f.value));
    let text = about.text.as_ref().is_none_or(|t| line.message.contains(t));
    let trace = about.trace.is_none_or(|t| line.trace == Some(t));
    unit && target && level && fields && text && trace
}

impl Source for FakeSource {
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap> {
        let mut found: Vec<&Line> = self
            .lines
            .iter()
            .filter(|line| scan.window.holds(line.at) && passes(line, scan.about))
            .collect();
        found.sort_by_key(|line| line.at);
        if scan.order == Order::Newest {
            found.reverse();
        }
        let mut gaps = self.gaps.clone();
        for (read, line) in (0_u64..).zip(found) {
            if read >= scan.read_max.get() {
                gaps.push(Gap::Cut {
                    what: "records read".to_owned(),
                    given: Count::new(read),
                    of: None,
                });
                break;
            }
            if each(line.clone()) == ControlFlow::Break(()) {
                break;
            }
        }
        gaps
    }

    fn runs(&self, _window: Window, _about: &About, _sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
        (self.runs.clone(), Vec::new())
    }

    fn begins(&self) -> Vec<Begin> {
        self.begins.clone()
    }
}

/// A line of program `unit` on the PC `north`, at `at` nanoseconds, whose message is its kind.
pub fn line(at: i64, unit: &str, level: Level, message: &str) -> Line {
    Line {
        at: Utc(at),
        error: Some(Nanos::new(0)),
        place: Place {
            host: "north".to_owned(),
            unit: unit.to_owned(),
            source: SourceKind::Run,
            run: "1".to_owned(),
        },
        level,
        target: unit.to_owned(),
        kind: message.to_owned(),
        message: message.to_owned(),
        fields: Vec::new(),
        thread: "main".to_owned(),
        trace: None,
        span: None,
        parent: None,
        elapsed: None,
        repeats: None,
    }
}

/// `line` with the plain field `name`.
pub fn with_field(mut line: Line, name: &str, value: &str) -> Line {
    line.fields.push(Field {
        name: name.to_owned(),
        value: Shown::Value(value.to_owned()),
    });
    line
}

/// `line` in the trace whose id repeats `trace`.
pub fn in_trace(mut line: Line, trace: u8) -> Line {
    line.trace = Some(TraceId([trace; 16]));
    line
}

/// `line` as the span whose id repeats `span`, `elapsed` long, in the span whose id repeats `parent`.
pub fn as_span(mut line: Line, span: u8, elapsed: Nanos<u64>, parent: Option<u8>) -> Line {
    line.span = Some(SpanId([span; 8]));
    line.parent = parent.map(|p| SpanId([p; 8]));
    line.elapsed = Some(elapsed);
    line
}
