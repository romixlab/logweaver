//! What was found, and what is not known.

use exact_units::{Count, Nanos, units};
use shrink_wrap::prelude::*;

use crate::kind::KindOwned;
use crate::line::{LineOwned, PlaceOwned};
use crate::question::Sight;
use crate::time::{Utc, Window};

/// The answer to a question: of one PC, or merged from several.
///
/// The lists a question did not want stay empty. An empty list that was wanted means none was found, unless a gap
/// says otherwise.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct AnswerOwned {
    /// The PCs that answered, by name.
    pub hosts: Vec<String>,
    /// The window it covers.
    pub window: Window,
    /// What the asker was allowed to see.
    pub sight: Sight,
    /// The failures by kind, the nearest to the moment of interest first, else the newest.
    pub failures: Vec<FailureOwned>,
    /// The lines asked for.
    pub lines: Vec<LineOwned>,
    /// The runs that touch the window, by start.
    pub runs: Vec<RunInfoOwned>,
    /// What changed, the newest first.
    pub changes: Vec<ChangeOwned>,
    /// What else failed at the time of the first failure.
    pub beside: Vec<BesideOwned>,
    /// The history of each kind of failure.
    pub history: Vec<HistoryOwned>,
    /// What stopped logging, the longest silent first.
    pub quiet: Vec<QuietOwned>,
    /// The slowest requests, the slowest first.
    pub slow: Vec<SlowOwned>,
    /// What the answer lacks.
    pub gaps: Vec<GapOwned>,
}

impl AnswerOwned {
    /// An answer of `host` that found nothing yet.
    pub fn empty(host: &str, window: Window, sight: Sight) -> Self {
        Self {
            hosts: vec![host.to_owned()],
            window,
            sight,
            failures: Vec::new(),
            lines: Vec::new(),
            runs: Vec::new(),
            changes: Vec::new(),
            beside: Vec::new(),
            history: Vec::new(),
            quiet: Vec::new(),
            slow: Vec::new(),
            gaps: Vec::new(),
        }
    }
}

/// Errors of one kind in the window.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct FailureOwned {
    /// The kind.
    pub kind: KindOwned,
    /// The error the failure is shown by: the nearest to the moment of interest, else the newest.
    pub line: LineOwned,
    /// How many errors of the kind the window holds.
    pub count: Count<units::Line, u64>,
    /// Why, as far as the logs say.
    pub cause: CauseOwned,
    /// The lines that belong to `line`, by time, from every program and PC.
    pub related: Vec<LinkedOwned>,
}

/// Why something failed, as the logs say it. Never a guess.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum CauseOwned {
    /// The error names its cause: the text of its cause field, or the last part of its error chain.
    Named(String),
    /// An earlier error or warning linked by trace or field, the first of its chain.
    Earlier(LinkedOwned),
    /// No line names the cause.
    NotLogged,
}

/// A line and what links it to the line asked about.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct LinkedOwned {
    /// The line.
    pub line: LineOwned,
    /// What links it.
    pub by: LinkOwned,
}

/// What links two lines, the strongest first.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize), ww_repr = u4)]
pub enum LinkOwned {
    /// One trace.
    Trace,
    /// The same value of a plain field, by the field's name: a turn id, a request id.
    Field(String),
    /// The time alone: shown for context, never as a cause.
    Time,
}

/// Something that changed: an install, a setting, a login, a unit started or stopped.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct ChangeOwned {
    /// The line that records it.
    pub line: LineOwned,
    /// What kind of change: `install`, `config`, `unit`.
    pub what: String,
    /// What was changed.
    pub subject: String,
    /// What it was before; empty when the line does not say.
    pub from: String,
    /// What it is since; empty when the line does not say.
    pub to: String,
    /// Who or what changed it; empty when the line does not say.
    pub by: String,
}

/// A kind of failure that occurred near another one's time.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct BesideOwned {
    /// The kind.
    pub kind: KindOwned,
    /// Where.
    pub place: PlaceOwned,
    /// Its first error near that time.
    pub first: Utc,
    /// How many were near that time.
    pub count: Count<units::Line, u64>,
}

/// Since when and how often a kind of failure occurs, over all files kept.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct HistoryOwned {
    /// The kind.
    pub kind: KindOwned,
    /// Where its first error was; the run is left out.
    pub place: PlaceOwned,
    /// Its first error.
    pub since: Since,
    /// Its newest error.
    pub last: Utc,
    /// How many there are.
    pub count: Count<units::Line, u64>,
    /// How they are spread over time.
    pub pace: PaceOwned,
}

/// When something began, as far as the files kept go back.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum Since {
    /// It began then: the files before hold none.
    Exactly(Utc),
    /// It began then or earlier: the files begin there.
    AtLeast(Utc),
}

/// How the errors of a kind are spread over time.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum PaceOwned {
    /// Too few to say.
    Few,
    /// One every so often: the median time between two.
    Steady(Nanos<u64>),
    /// In bursts, by time.
    Bursts(Vec<Burst>),
}

/// Errors close together.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize))]
pub struct Burst {
    /// The first.
    pub first: Utc,
    /// The last.
    pub last: Utc,
    /// How many.
    pub count: Count<units::Line, u64>,
}

/// A kind of line that came regularly and stopped.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct QuietOwned {
    /// The kind.
    pub kind: KindOwned,
    /// Where.
    pub place: PlaceOwned,
    /// Its last line.
    pub last: Utc,
    /// The median time between two lines before.
    pub every: Nanos<u64>,
    /// How many lines that rests on.
    pub count: Count<units::Line, u64>,
}

/// A slow request: a span without a parent in the logs read.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct SlowOwned {
    /// The request's span.
    pub line: LineOwned,
    /// Where its time went, the largest share first. The shares do not overlap and add up to the span's time.
    pub shares: Vec<ShareOwned>,
}

/// A share of a request's time.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct ShareOwned {
    /// The spans it was spent in; `None` for time between processes: a caller's span less the spans that continue it.
    pub kind: Option<KindOwned>,
    /// Where.
    pub place: PlaceOwned,
    /// How long.
    pub elapsed: Nanos<u64>,
}

/// A run of a program.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct RunInfoOwned {
    /// Which run.
    pub place: PlaceOwned,
    /// The program's version, with its git commit where known.
    pub version: String,
    /// When it started.
    pub started: Utc,
    /// How it ended.
    pub end: RunEnd,
    /// When its last record was; `None` when it has none.
    pub last: Option<Utc>,
    /// Its last lines, the oldest first.
    pub last_lines: Vec<LineOwned>,
    /// Its threads and what they logged.
    pub threads: Vec<ThreadUseOwned>,
    /// The lanes it uses; `None` where they were not asked for ([`crate::Wanted::Lanes`]).
    #[since = "w1.1"]
    #[default = None]
    pub lanes: Option<LanesUseOwned>,
}

/// The lanes a run uses, of those it may have. A thread takes one for each depth of its spans.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct LanesUseOwned {
    /// How many it uses. Those a limit of the answer leaves out count too.
    pub used: Count<units::Item, u64>,
    /// How many it may use: a record that needs one more is lost. `None` when the run does not say.
    pub max: Option<Count<units::Item, u32>>,
    /// Its lanes, in the order of their first marks; one without a mark comes last.
    pub lanes: Vec<LaneUseOwned>,
}

/// A lane of a run: the marks of a thread at one depth, or async spans.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct LaneUseOwned {
    /// The name of its thread; `shared` and `shared #2` on for threads without one, `async` for async spans.
    pub thread: String,
    /// How many spans of the thread were open around its marks; the number of a lane of async spans.
    pub depth: u16,
    /// Its marks.
    pub records: Count<units::Record, u64>,
    /// When its first mark began; `None` when it has none.
    pub first: Option<Utc>,
    /// When its last mark ended; `None` when it has none.
    pub last: Option<Utc>,
}

/// How a run ended.
#[derive_shrink_wrap(borrowed, owned, derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum RunEnd {
    /// The program ended its log.
    Finished,
    /// The log stops without an end: the process was killed or crashed, or the PC went down.
    Killed,
    /// A process still writes it.
    Running,
}

/// What one thread of a run logged.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize))]
pub struct ThreadUseOwned {
    /// Its name.
    pub thread: String,
    /// Its records.
    pub records: Count<units::Record, u64>,
    /// Its first record.
    pub first: Utc,
    /// Its last record.
    pub last: Utc,
}

/// What an answer lacks. Each gap is a part of the answer, not an error.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum GapOwned {
    /// Records or lines were lost before they were saved.
    Lost {
        /// Which log.
        place: PlaceOwned,
        /// Where they were lost.
        by: LostByOwned,
        /// How many.
        count: Count<units::Record, u64>,
    },
    /// A log could not be read, or a part of it.
    Unreadable {
        /// Which: a folder, a file, the journal.
        what: String,
        /// Why: the error with its causes.
        why: String,
    },
    /// A right is missing to read a source.
    NoRight {
        /// Which source.
        what: String,
        /// The right: a group, a scope.
        right: String,
    },
    /// A PC did not answer.
    HostSilent {
        /// Its name.
        host: String,
        /// Why.
        why: String,
    },
    /// A log begins after the window does.
    BeginsLater {
        /// Which log.
        place: PlaceOwned,
        /// Where it begins.
        at: Utc,
    },
    /// A PC's clock could not be put on UTC, or only within this error.
    Clock {
        /// Its name.
        host: String,
        /// How far its times may be off; `None` when unknown.
        error: Option<Nanos<u64>>,
    },
    /// A limit cut a list or the reading.
    Cut {
        /// What was cut: `lines`, `failures`, `records read`.
        what: String,
        /// How many were given or read.
        given: Count<units::Item, u64>,
        /// How many there are; `None` when not counted.
        of: Option<Count<units::Item, u64>>,
    },
}

/// Where records were lost.
#[derive_shrink_wrap(owned, derive(Clone, Debug, PartialEq, Eq, serde::Serialize), ww_repr = u4)]
pub enum LostByOwned {
    /// A thread's buffer was full.
    Buffer,
    /// The writer had no room, or the store refused.
    Writer,
    /// A target's byte budget was used up; the target.
    Budget(String),
    /// The echo's queue was full: lines missing in the journal, not in the run.
    Echo,
    /// Another loss the run counts; its name.
    Other(String),
}
