//! Where lines come from: a source scans a window and hands out what passes a filter.
//!
//! The runs of programs are one source ([`crate::runs::RunSource`]), the systemd journal another
//! ([`crate::journal::JournalSource`]). Everything that answers a question reads lines from sources alone, so a new
//! source needs no change there.

use std::ops::ControlFlow;

use exact_units::{Count, units};
use logweaver_answer::{About, Gap, Line, Order, Place, RunInfo, Sight, Utc, Window};

/// What a scan looks for.
#[derive(Clone, Copy, Debug)]
pub struct Scan<'a> {
    /// The stretch of time.
    pub window: Window,
    /// Which lines pass.
    pub about: &'a About,
    /// What the asker may see. A source puts shapes in place of hidden values before it filters.
    pub sight: Sight,
    /// Which lines come first.
    pub order: Order,
    /// Records the source looks at most; past it the scan ends with [`Gap::Cut`].
    pub read_max: Count<units::Record, u64>,
}

/// Takes the lines of a scan, one at a time; it breaks the scan off when it has enough.
pub type Each<'a> = dyn FnMut(Line) -> ControlFlow<()> + 'a;

/// Where a log begins: nothing before is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Begin {
    /// Which log. Its run is empty: a log is all runs of a program.
    pub place: Place,
    /// Its first record.
    pub at: Utc,
}

/// A source of lines.
///
/// A source never fails: what it cannot read is a gap of the answer, and it goes on with the rest. It only reads: no
/// file is locked, created or changed.
pub trait Source {
    /// Hands the lines that pass `scan` to `each`, ordered by time as `scan.order` says, over all its programs.
    ///
    /// The lines are not folded. What it could not read is returned, a record lost in the window included.
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap>;

    /// The runs that touch the window of the programs asked about, by start; none for a source without runs.
    fn runs(&self, _window: Window, _about: &About, _sight: Sight) -> (Vec<RunInfo>, Vec<Gap>) {
        (Vec::new(), Vec::new())
    }

    /// The runs [`Self::runs`] gives, each with the lanes it uses ([`RunInfo::lanes`]) in place of its last lines and
    /// threads; none for a source without runs.
    fn lanes(&self, _window: Window, _about: &About) -> (Vec<RunInfo>, Vec<Gap>) {
        (Vec::new(), Vec::new())
    }

    /// Whether its lines may carry a trace or a join field ([`crate::why::JOIN_FIELDS`]).
    ///
    /// False means that no line of it carries either, so nobody scans it for the lines linked to a failure. It has no spans
    /// then, since a span has a trace, so nobody scans it for slow requests.
    fn has_links(&self) -> bool {
        true
    }

    /// Where each of its logs begins.
    fn begins(&self) -> Vec<Begin>;
}

/// Scans several sources as one: their lines in one order, their gaps together.
///
/// It reads a source to its end before it hands on the first line, so it keeps at most `keep_max` lines: the first
/// ones in the scan's order. When there were more, a [`Gap::Cut`] says so.
pub fn lines(sources: &[&dyn Source], scan: Scan<'_>, keep_max: Count<units::Line, u64>) -> (Vec<Line>, Vec<Gap>) {
    let mut kept = Vec::new();
    let mut gaps = Vec::new();
    let mut cut = false;
    let max = usize::try_from(keep_max.get()).unwrap_or(usize::MAX);
    for source in sources {
        let mut taken = 0_usize;
        gaps.extend(source.scan(scan, &mut |line| {
            // The first `max` lines of each source hold the first `max` of all
            if taken >= max {
                cut = true;
                return ControlFlow::Break(());
            }
            taken = taken.saturating_add(1);
            kept.push(line);
            ControlFlow::Continue(())
        }));
    }
    match scan.order {
        Order::Newest => kept.sort_by_key(|line| std::cmp::Reverse(line.at)),
        _ => kept.sort_by_key(|line| line.at),
    }
    cut |= kept.len() > max;
    kept.truncate(max);
    if cut {
        gaps.push(Gap::Cut {
            what: "lines".to_owned(),
            given: Count::new(u64::try_from(kept.len()).unwrap_or(u64::MAX)),
            of: None,
        });
    }
    (kept, gaps)
}
