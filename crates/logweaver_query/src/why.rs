//! The failures of a window: one per kind, its cause and the lines that belong to it.
//!
//! A failure is a record of level error, a unit that systemd says failed, or a run that was killed. The lines that
//! belong to it are looked for from an hour before it to 10 minutes after it.
//! A request may begin before the window does.

use std::cmp::Reverse;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

use exact_units::{Count, Nanos, units};
use logweaver_answer::{
    About, Answer, Cause, Failure, FieldIs, Gap, Kind, Line, Link, Linked, Order, Place, Question, Repeats, RunEnd,
    RunInfo, Shown, Utc, Window,
};
use logweaver_core::{Level, SpanId, TraceId};

use crate::ask::Desk;
use crate::changes::{CHANGED_TARGET, DECIDED_TARGET, of_systemd, unit_failed};
use crate::journal::{SYSTEMD_TARGET, may_mix, mixed};
use crate::source::Scan;

/// Fields that name the cause of an error, in the order they are looked for.
pub const CAUSE_FIELDS: [&str; 4] = ["cause", "error", "err", "reason"];

/// Plain fields whose shared value joins lines where the trace was not carried on.
pub const JOIN_FIELDS: [&str; 6] = ["turn", "request", "session", "job", "message_id", "trace_id"];

/// The field whose value many turns and requests share.
const SESSION: &str = "session";

/// The fields that say which request a line is of: lines that differ in one belong to different requests.
const SCOPES: [&str; 3] = [SESSION, "turn", "request"];

/// Lines given with a failure.
pub const RELATED_MAX: usize = 100;

/// How far before a failure its lines are looked for: 1 hour. An older beginning of its trace is not found.
pub(crate) const LINK_BEFORE: Nanos<i64> = Nanos::new(3_600 * 1_000_000_000);

/// How far after a failure its lines are looked for: 10 minutes. A caller may give up later than what it called.
pub(crate) const LINK_AFTER: Nanos<i64> = Nanos::new(600 * 1_000_000_000);

/// How far before a failure that nothing links its program's lines are shown: 1 minute.
const NEARBY_BEFORE: Nanos<i64> = Nanos::new(60 * 1_000_000_000);

/// How far after a failure that nothing links its program's lines are shown: 5 seconds.
const NEARBY_AFTER: Nanos<i64> = Nanos::new(5 * 1_000_000_000);

/// Kinds of failure told apart in one window; past it a new kind is left out, which the answer says.
const KINDS_MAX: usize = 4096;

/// Errors of one window kept, to look among them again.
const ERRORS_MAX: usize = 4096;

/// Failures of one answer, the first ones: the lines of each take a few scans.
const FAILURES_MAX: usize = 32;

/// How far apart failures may be to share their scans: 1 hour, about the stretch looked at for one.
const TOGETHER: Nanos<i64> = Nanos::new(3_600 * 1_000_000_000);

/// Lines gathered for one failure or by one scan, repeats folded.
const GATHERED_MAX: usize = 2000;

/// Lines that stay when there were more than [`GATHERED_MAX`], the best ones.
const GATHERED_KEPT: usize = 1000;

/// Other traces followed for one failure: those of lines that share a field's value with it.
const TRACES_MAX: usize = 4;

/// Spans of a scan remembered, to find the ones around a line.
const SPANS_MAX: usize = 1 << 14;

/// Spans around a line asked for a field of [`JOIN_FIELDS`], from the inside out.
const DEPTH_MAX: usize = 64;

/// The kind of the line that stands for a run that was killed: no record says it.
const KILLED: &str = "the run stopped without an end";

/// The target of the line that stands for a run that was killed.
pub(crate) const RUN_TARGET: &str = "logweaver";

/// The errors of a question's window, read once for all parts of its answer.
pub(crate) struct Errors {
    /// Every kind of failure in the window that the question is about, at most [`KINDS_MAX`].
    pub(crate) kinds: BTreeSet<Kind>,
    groups: BTreeMap<Kind, Group>,
    /// All errors of the window; `None` when the question is not about all, or there are more than [`ERRORS_MAX`].
    all: Option<Vec<Line>>,
}

impl Errors {
    /// Reads those `question` is about. What could not be read is a gap of `answer`.
    pub(crate) fn read(desk: Desk<'_>, question: &Question, answer: &mut Answer) -> Self {
        let mut groups: BTreeMap<Kind, Group> = BTreeMap::new();
        let mut more = false;
        let about = About {
            level: None,
            ..question.about.clone()
        };
        let mut all = (about == About::default()).then(Vec::new);
        let gaps = errors(desk, question, question.window, &question.about, &mut |line| {
            if all.as_ref().is_some_and(|all| all.len() >= ERRORS_MAX) {
                all = None;
            }
            if let Some(all) = &mut all {
                all.push(line.clone());
            }
            let kind = line.kind();
            if let Some(group) = groups.get_mut(&kind) {
                group.count = Count::new(group.count.get().saturating_add(1));
                if nearness(&line, question.at) < nearness(&group.line, question.at) {
                    group.line = line;
                }
            } else if groups.len() < KINDS_MAX {
                let count = Count::new(1);
                groups.insert(kind, Group { line, count });
            } else {
                more = true;
            }
        });
        answer.gaps.extend(gaps);
        if more {
            answer.gaps.push(cut("kinds of failure", groups.len(), None));
        }
        Self {
            kinds: groups.keys().cloned().collect(),
            groups,
            all,
        }
    }

    /// Hands the errors of every program in `window` to `each`, in no order. Only what was not read yet is scanned.
    pub(crate) fn near(
        &self,
        desk: Desk<'_>,
        question: &Question,
        window: Window,
        each: &mut dyn FnMut(Line),
    ) -> Vec<Gap> {
        let about = About::default();
        let Some(all) = &self.all else {
            return errors(desk, question, window, &about, each);
        };
        for line in all.iter().filter(|line| window.holds(line.at)) {
            each(line.clone());
        }
        let before = Window {
            to: window.to.min(question.window.from),
            ..window
        };
        let after = Window {
            from: window.from.max(question.window.to),
            ..window
        };
        let unread = [before, after].into_iter().filter(|part| part.from < part.to);
        unread
            .flat_map(|part| errors(desk, question, part, &about, each))
            .collect()
    }
}

/// Fills the answer's failures: `errors` by kind, the nearest to the moment of interest first.
///
/// Each has its cause and the lines linked to it: those of its trace in every program, then those that share the
/// value of a field of [`JOIN_FIELDS`]. A line of its trace that names another session, turn or request is shown
/// and is not its cause. Warnings that repeat across the window are folded and never push out a line of the trace.
pub(crate) fn failures(desk: Desk<'_>, question: &Question, errors: &Errors, answer: &mut Answer) {
    let mut groups: Vec<(&Kind, &Group)> = errors.groups.iter().collect();
    groups.sort_by_key(|(_, group)| nearness(&group.line, question.at));
    let total = groups.len();
    let given = usize::try_from(question.limits.given_max.get()).unwrap_or(usize::MAX);
    groups.truncate(given.min(FAILURES_MAX));
    if groups.len() < total {
        answer.gaps.push(cut("failures", groups.len(), Some(total)));
    }
    let errors = groups.iter().map(|(_, group)| group.line.clone()).collect();
    let cases = Links { desk, question }.of(errors, &mut answer.gaps);
    for ((kind, group), case) in groups.into_iter().zip(cases) {
        if group.count.get() > 1 && may_mix(kind, group.line.place.source) {
            answer.gaps.push(mixed());
        }
        let more = case.gathered.more;
        let lines = case.gathered.lines.into_iter();
        let (others, own): (Vec<_>, Vec<_>) = lines.partition(|(fold, _)| fold.within.another);
        let mut related: Vec<Linked> = own.into_iter().map(|(_, linked)| linked).collect();
        let cause = cause(&group.line, &related);
        related.extend(others.into_iter().map(|(_, linked)| linked));
        answer.gaps.extend(keep_best(&mut related, more, group.line.at));
        answer.failures.push(Failure {
            kind: kind.clone(),
            line: group.line.clone(),
            count: group.count,
            cause,
            related,
        });
    }
}

/// The cause of `error`, from what it says and the lines linked to it.
///
/// It is the first of these that is there:
///
/// 1. A field of [`CAUSE_FIELDS`]: its text whole, of listed causes the last. A hidden one reads as its shape.
/// 2. The earliest error or warning of `related` before it, linked by trace or field. A line linked by time alone is
///    never a cause.
/// 3. The end of its message, as in `it failed: disk full`.
/// 4. The result systemd gives for a failed unit.
///
/// Else it is [`Cause::NotLogged`].
pub fn cause(error: &Line, related: &[Linked]) -> Cause {
    if let Some(named) = named(error) {
        return Cause::Named(named);
    }
    let earliest = related
        .iter()
        .filter(|linked| may_cause(linked, error))
        .min_by_key(|linked| linked.line.at);
    if let Some(linked) = earliest {
        return Cause::Earlier(linked.clone());
    }
    let said = if of_systemd(error) {
        // The text systemd puts after a colon is a unit's description
        error.field("unit_result").filter(|_| unit_failed(error))
    } else {
        message_end(&error.message)
    };
    said.map_or(Cause::NotLogged, |said| Cause::Named(said.to_owned()))
}

/// Hands the errors of `window` that pass `about` to `each`.
///
/// They are records of level error, units that systemd says failed and runs that were killed. The level of `about` is
/// not looked at.
pub(crate) fn errors(
    desk: Desk<'_>,
    question: &Question,
    window: Window,
    about: &About,
    each: &mut dyn FnMut(Line),
) -> Vec<Gap> {
    let logged = About {
        level: Some(Level::Error),
        ..about.clone()
    };
    let scan = Scan {
        window,
        about: &logged,
        sight: desk.sight,
        order: Order::Newest,
        read_max: question.limits.read_max,
    };
    let mut gaps = Vec::new();
    for source in desk.sources {
        gaps.extend(source.scan(scan, &mut |line| {
            each(line);
            ControlFlow::Continue(())
        }));
    }
    if about.targets.is_empty() || about.targets.iter().any(|t| t == SYSTEMD_TARGET) {
        let said = About {
            level: None,
            targets: vec![SYSTEMD_TARGET.to_owned()],
            ..about.clone()
        };
        let scan = Scan { about: &said, ..scan };
        for source in desk.sources {
            gaps.extend(source.scan(scan, &mut |line| {
                // Those of level error came with the scan before
                if line.level != Level::Error && unit_failed(&line) {
                    each(line);
                }
                ControlFlow::Continue(())
            }));
        }
    }
    gaps.extend(killed(desk, window, about, each));
    gaps
}

/// The window from `before` before `at` up to and with `after` after it.
pub(crate) fn around(at: Utc, before: Nanos<i64>, after: Nanos<i64>) -> Window {
    Window {
        from: Utc(at.0.saturating_sub(before.get())),
        to: Utc(at.0.saturating_add(after.get()).saturating_add(1)),
    }
}

/// The gap of a list cut to `given` items of `of`, when they were counted.
pub(crate) fn cut(what: &str, given: usize, of: Option<usize>) -> Gap {
    let items = |n: usize| Count::new(u64::try_from(n).unwrap_or(u64::MAX));
    Gap::Cut {
        what: what.to_owned(),
        given: items(given),
        of: of.map(items),
    }
}

/// The errors of one kind: the one shown and how many there are.
struct Group {
    line: Line,
    count: Count<units::Line, u64>,
}

/// Orders lines by their distance to the moment of interest, then the newest first.
fn nearness(line: &Line, at: Option<Utc>) -> (u64, Reverse<Utc>) {
    (at.map_or(0, |at| line.at.0.abs_diff(at.0)), Reverse(line.at))
}

/// Hands a line for each run of `window` that was killed to `each`. It has no field, text or trace, so a question
/// about one of these is not about it.
///
/// What the runs lost and which of their lists were cut is of their whole time, so it is no gap here: the scans of
/// the window name its own.
fn killed(desk: Desk<'_>, window: Window, about: &About, each: &mut dyn FnMut(Line)) -> Vec<Gap> {
    let units = About {
        units: about.units.clone(),
        level: about.level,
        ..About::default()
    };
    if *about != units {
        return Vec::new();
    }
    let mut gaps = Vec::new();
    for source in desk.sources {
        let (runs, unread) = source.runs(window, &units, desk.sight);
        let of_window = |gap: &Gap| !matches!(gap, Gap::Lost { .. } | Gap::Cut { .. });
        gaps.extend(unread.into_iter().filter(of_window));
        for run in runs {
            let line = killed_line(&run);
            let asked = units.units.is_empty() || units.units.contains(&run.place.unit);
            if run.end == RunEnd::Killed && asked && window.holds(line.at) {
                each(line);
            }
        }
    }
    gaps
}

fn killed_line(run: &RunInfo) -> Line {
    Line {
        at: run.last.unwrap_or(run.started),
        error: None,
        place: run.place.clone(),
        level: Level::Error,
        target: RUN_TARGET.to_owned(),
        kind: KILLED.to_owned(),
        message: KILLED.to_owned(),
        fields: Vec::new(),
        thread: String::new(),
        trace: None,
        span: None,
        parent: None,
        elapsed: None,
        repeats: None,
    }
}

/// A failure whose lines are looked for.
struct Case {
    error: Line,
    /// The join fields of the error and of the spans around it.
    joins: Vec<FieldIs>,
    /// The other traces that a field joins to it, each with its link.
    traces: Vec<(TraceId, Link)>,
    /// Whether the lines of its own trace were taken.
    traced: bool,
    /// The first of [`Self::joins`] whose lines are not taken yet.
    joined: usize,
    /// The first of [`Self::traces`] whose lines are not taken yet.
    followed: usize,
    gathered: Gathered,
    /// Whether there were more than [`TRACES_MAX`] traces.
    more_traces: bool,
    /// Whether more than [`DEPTH_MAX`] spans were around the error or a line.
    deep: bool,
}

impl Case {
    fn new(error: Line) -> Self {
        Self {
            joins: joins_of(&error),
            traces: Vec::new(),
            traced: false,
            joined: 0,
            followed: 0,
            gathered: Gathered::near(vec![error.at]),
            more_traces: false,
            deep: false,
            error,
        }
    }

    /// Asks `next` for what `known` lacks of its trace, its join fields and the traces they led to.
    fn want(&self, known: &Reads, next: &mut Reads) {
        let traces = self.traces.iter().map(|(trace, _)| *trace);
        for trace in self.error.trace.into_iter().chain(traces) {
            if known.of_trace(trace).is_none() {
                next.want_trace(trace);
            }
        }
        for join in &self.joins {
            if known.of_field(join).is_none() {
                next.want_field(join);
            }
        }
    }

    /// Takes what `known` holds for it, up to the first thing not read yet.
    ///
    /// The order is always one: its trace, whose spans may name more fields, then the fields, then the traces they
    /// led to. So a line is linked by the first of them that it has.
    fn advance(&mut self, known: &Reads) {
        if !self.traced
            && let Some(read) = self.error.trace.and_then(|trace| known.of_trace(trace))
        {
            self.traced = true;
            self.take_trace(read);
        }
        while let Some(join) = self.joins.get(self.joined).cloned() {
            let Some(read) = known.of_field(&join) else {
                return;
            };
            self.take_joined(read, &Link::Field(join.name));
            self.joined = self.joined.saturating_add(1);
        }
        while let Some((trace, by)) = self.traces.get(self.followed).cloned() {
            let Some(read) = known.of_trace(trace) else {
                return;
            };
            self.take_joined(read, &by);
            self.followed = self.followed.saturating_add(1);
        }
    }

    /// Takes the lines of `read` that lie in `window`, linked by `by`.
    fn take(&mut self, read: &Read, window: Window, by: &Link) {
        self.gathered.more |= read.lines.more;
        let (own, _) = read.spans.names(&self.error);
        for linked in read.lines.by_time() {
            let line = &linked.line;
            if self.may_have(line, window) {
                let (named, deep) = read.spans.names(line);
                let is_trace = *by == Link::Trace;
                self.deep |= is_trace && deep;
                let another = is_trace && of_another(line, &named, by, &own);
                self.gather(line, by, another);
            }
        }
    }

    /// Takes the lines of its own trace, and the join fields of the spans around it.
    fn take_trace(&mut self, read: &Read) {
        let (joins, deep) = read.spans.joins(&self.error);
        self.joins = joins;
        self.deep |= deep;
        self.take(read, around(self.error.at, LINK_BEFORE, LINK_AFTER), &Link::Trace);
    }

    /// Takes the lines of `read` that a field joins, or that are of a trace a field joins.
    ///
    /// Left out are lines of another session, turn or request, and those that came before: the lines of its own trace
    /// and those with a join field already taken.
    fn take_joined(&mut self, read: &Read, by: &Link) {
        self.gathered.more |= read.lines.more;
        let window = around(self.error.at, LINK_BEFORE, LINK_AFTER);
        for linked in read.lines.by_time() {
            let line = &linked.line;
            let own = line.trace.is_some() && line.trace == self.error.trace;
            let before = own || self.joins.iter().take(self.joined).any(|join| has(line, join));
            if before || !self.may_have(line, window) {
                continue;
            }
            let (named, deep) = read.spans.names(line);
            self.deep |= deep;
            if of_another(line, &named, by, &self.joins) {
                continue;
            }
            self.follow(line.trace, by);
            self.gather(line, by, false);
        }
    }

    /// Notes a trace to follow. A session holds the traces of many requests, so it leads to none.
    fn follow(&mut self, trace: Option<TraceId>, by: &Link) {
        let Some(trace) = trace else {
            return;
        };
        if is_session(by) || self.traces.iter().any(|(known, _)| *known == trace) {
            return;
        }
        if self.traces.len() < TRACES_MAX {
            self.traces.push((trace, by.clone()));
        } else {
            self.more_traces = true;
        }
    }

    fn may_have(&self, line: &Line, window: Window) -> bool {
        *line != self.error && window.touches(line.at, times(line).last)
    }

    /// Adds a line; `another` says that it names another request than the failure.
    fn gather(&mut self, line: &Line, by: &Link, another: bool) {
        let linked = Linked {
            line: line.clone(),
            by: by.clone(),
        };
        let within = Within {
            another,
            ..Within::default()
        };
        self.gathered.add(linked, within, false);
    }
}

/// The cases by time, in groups whose errors lie at most `apart` after the first of their group.
fn together(mut cases: Vec<&mut Case>, apart: Nanos<i64>) -> Vec<Vec<&mut Case>> {
    cases.sort_by_key(|case| case.error.at);
    let mut groups: Vec<Vec<&mut Case>> = Vec::new();
    for case in cases {
        let at = case.error.at;
        match groups.last_mut() {
            Some(group)
                if group
                    .first()
                    .is_some_and(|first| at.0.saturating_sub(first.error.at.0) <= apart.get()) =>
            {
                group.push(case);
            }
            _ => groups.push(vec![case]),
        }
    }
    groups
}

/// The window that holds `before` before and `after` after each of `errors`.
fn covering(errors: &[Line], before: Nanos<i64>, after: Nanos<i64>) -> Window {
    let first = errors.iter().map(|error| error.at).min().unwrap_or(Utc(0));
    let last = errors.iter().map(|error| error.at).max().unwrap_or(Utc(0));
    Window {
        from: around(first, before, after).from,
        to: around(last, before, after).to,
    }
}

/// What a scan found of one trace, one value of a field or one program.
struct Read {
    lines: Gathered,
    spans: Spans,
}

impl Read {
    /// Nothing yet, for failures that occurred at `moments`.
    fn near(moments: &[Utc]) -> Self {
        Self {
            lines: Gathered::near(moments.to_vec()),
            spans: Spans::default(),
        }
    }

    /// Adds a line; one that is a failure itself stays `alone`.
    fn add(&mut self, line: &Line, alone: bool) {
        self.spans.add(line);
        let linked = Linked {
            line: line.clone(),
            by: Link::Time,
        };
        self.lines.add(linked, Within::of(line), alone);
    }
}

/// What scans look for on behalf of several failures, each thing with what was found of it.
#[derive(Default)]
struct Reads {
    /// When the failures occurred.
    moments: Vec<Utc>,
    traces: BTreeMap<[u8; 16], Read>,
    /// By the name of the field, then its value.
    fields: BTreeMap<String, BTreeMap<String, Read>>,
    /// The programs whose lines are wanted, whatever they hold.
    units: BTreeMap<String, Read>,
}

impl Reads {
    /// Nothing wanted yet, for `errors`.
    fn near(errors: &[Line]) -> Self {
        Self {
            moments: errors.iter().map(|error| error.at).collect(),
            ..Self::default()
        }
    }

    fn want_trace(&mut self, trace: TraceId) {
        let moments = &self.moments;
        self.traces.entry(trace.0).or_insert_with(|| Read::near(moments));
    }

    fn want_field(&mut self, join: &FieldIs) {
        let moments = &self.moments;
        let values = self.fields.entry(join.name.clone()).or_default();
        values.entry(join.value.clone()).or_insert_with(|| Read::near(moments));
    }

    fn want_unit(&mut self, unit: &str) {
        let moments = &self.moments;
        self.units.entry(unit.to_owned()).or_insert_with(|| Read::near(moments));
    }

    fn of_trace(&self, trace: TraceId) -> Option<&Read> {
        self.traces.get(&trace.0)
    }

    fn of_field(&self, join: &FieldIs) -> Option<&Read> {
        self.fields.get(&join.name)?.get(&join.value)
    }

    fn is_empty(&self) -> bool {
        self.traces.is_empty() && self.fields.is_empty() && self.units.is_empty()
    }

    /// The narrowest filter that passes everything wanted: a question names one trace, and all of its fields at once.
    fn about(&self) -> About {
        let mut about = About {
            units: self.units.keys().cloned().collect(),
            ..About::default()
        };
        let mut traces = self.traces.keys();
        let mut fields = self
            .fields
            .iter()
            .flat_map(|(name, values)| values.keys().map(move |value| (name, value)));
        match (traces.next(), fields.next()) {
            (Some(trace), None) if traces.next().is_none() => about.trace = Some(TraceId(*trace)),
            (None, Some((name, value))) if fields.next().is_none() => about.fields.push(FieldIs {
                name: name.clone(),
                value: value.clone(),
            }),
            _ => {}
        }
        about
    }

    /// Adds `line` to everything it belongs to.
    fn add(&mut self, line: &Line, alone: bool) {
        let trace = line.trace.and_then(|trace| self.traces.get_mut(&trace.0));
        let unit = self.units.get_mut(&line.place.unit);
        let fields = self.fields.iter_mut();
        let by_field = fields.filter_map(|(name, values)| values.get_mut(line.field(name)?));
        for read in trace.into_iter().chain(unit).chain(by_field) {
            read.add(line, alone);
        }
    }

    /// Takes over what `other` found.
    fn take(&mut self, other: Self) {
        self.traces.extend(other.traces);
        self.units.extend(other.units);
        for (name, values) in other.fields {
            self.fields.entry(name).or_default().extend(values);
        }
    }

    /// Whether one of them met more spans than are remembered.
    fn more_spans(&self) -> bool {
        let fields = self.fields.values().flat_map(BTreeMap::values);
        let mut reads = self.traces.values().chain(self.units.values()).chain(fields);
        reads.any(|read| read.spans.more)
    }
}

/// Looks for the lines that belong to failures.
#[derive(Clone, Copy)]
struct Links<'a> {
    desk: Desk<'a>,
    question: &'a Question,
}

impl Links<'_> {
    /// The lines linked to each of `errors`, in their order: by its trace, by a shared field, else by time.
    ///
    /// Errors close in time share their scans: one looks for all their traces and fields at once.
    fn of(self, errors: Vec<Line>, gaps: &mut Vec<Gap>) -> Vec<Case> {
        let mut cases: Vec<Case> = errors.into_iter().map(Case::new).collect();
        for mut group in together(cases.iter_mut().collect(), TOGETHER) {
            self.link(&mut group, gaps);
            self.nearby(group, gaps);
        }
        if cases.iter().any(|case| case.more_traces) {
            gaps.push(cut("traces joined by a field", TRACES_MAX, None));
        }
        if cases.iter().any(|case| case.deep) {
            gaps.push(cut("spans around a line", DEPTH_MAX, None));
        }
        cases
    }

    /// Gathers the lines linked by a trace or a field.
    ///
    /// The first scan looks for the traces of the errors and the fields they have. A second looks for the fields that
    /// spans around them gave and the traces that fields led to, a third for traces that only the second led to.
    fn link(self, cases: &mut [&mut Case], gaps: &mut Vec<Gap>) {
        let errors: Vec<Line> = cases.iter().map(|case| case.error.clone()).collect();
        let window = covering(&errors, LINK_BEFORE, LINK_AFTER);
        let mut known = Reads::default();
        loop {
            let mut next = Reads::near(&errors);
            for case in cases.iter() {
                case.want(&known, &mut next);
            }
            if next.is_empty() {
                return;
            }
            self.read(window, &mut next, &errors, gaps);
            known.take(next);
            for case in cases.iter_mut() {
                case.advance(&known);
            }
        }
    }

    /// Gathers the lines of its own program near each failure that nothing links.
    fn nearby(self, cases: Vec<&mut Case>, gaps: &mut Vec<Gap>) {
        let unlinked = cases.into_iter().filter(|case| case.gathered.lines.is_empty());
        for group in together(unlinked.collect(), NEARBY_BEFORE) {
            let errors: Vec<Line> = group.iter().map(|case| case.error.clone()).collect();
            let window = covering(&errors, NEARBY_BEFORE, NEARBY_AFTER);
            let mut near = Reads::near(&errors);
            for error in &errors {
                near.want_unit(&error.place.unit);
            }
            self.read(window, &mut near, &errors, gaps);
            for case in group {
                let window = around(case.error.at, NEARBY_BEFORE, NEARBY_AFTER);
                if let Some(read) = near.units.get(&case.error.place.unit) {
                    case.take(read, window, &Link::Time);
                }
            }
        }
    }

    /// Reads the lines of `window` that `wanted` looks for, in one scan of each source; those of `errors` stay apart.
    ///
    /// A source without links is read for the lines of programs only.
    fn read(self, window: Window, wanted: &mut Reads, errors: &[Line], gaps: &mut Vec<Gap>) {
        let about = wanted.about();
        let scan = Scan {
            window,
            about: &about,
            sight: self.desk.sight,
            order: Order::Oldest,
            read_max: self.question.limits.read_max,
        };
        let by_link = wanted.units.is_empty();
        for source in self.desk.sources.iter().filter(|source| !by_link || source.has_links()) {
            let unread = source.scan(scan, &mut |line| {
                wanted.add(&line, errors.contains(&line));
                ControlFlow::Continue(())
            });
            gaps.extend(unread.into_iter().filter(|gap| matters(self.question, gap)));
        }
        if wanted.more_spans() {
            gaps.push(cut("spans of a trace", SPANS_MAX, None));
        }
    }
}

/// Whether `gap` lacks something of the window asked about. A scan that starts before it may meet a log that begins
/// in between, which lacks nothing.
pub(crate) fn matters(question: &Question, gap: &Gap) -> bool {
    !matches!(gap, Gap::BeginsLater { at, .. } if *at <= question.window.from)
}

/// What joins other lines to a failure, as the failure and its lines show it.
pub(crate) struct Ties {
    trace: Option<TraceId>,
    joins: Vec<FieldIs>,
    traces: Vec<(TraceId, Link)>,
}

impl Ties {
    /// Those of `failure`.
    pub(crate) fn of(failure: &Failure) -> Self {
        let mut joins = joins_of(&failure.line);
        let mut traces = Vec::new();
        for linked in &failure.related {
            let Link::Field(name) = &linked.by else {
                continue;
            };
            if let Some(value) = linked.line.field(name)
                && !joins.iter().any(|join| join.name == *name)
            {
                joins.push(FieldIs {
                    name: name.clone(),
                    value: value.to_owned(),
                });
            }
            if let Some(trace) = linked.line.trace
                && !is_session(&linked.by)
            {
                traces.push((trace, linked.by.clone()));
            }
        }
        Self {
            trace: failure.line.trace,
            joins,
            traces,
        }
    }

    /// Whether `line` belongs to the failure by its trace or a field.
    pub(crate) fn hold(&self, line: &Line) -> bool {
        let named = joins_of(line);
        let ours = |by: &Link| !of_another(line, &named, by, &self.joins);
        let by_field = |join: &FieldIs| has(line, join) && ours(&Link::Field(join.name.clone()));
        (line.trace.is_some() && line.trace == self.trace)
            || self.joins.iter().any(by_field)
            || self
                .traces
                .iter()
                .any(|(trace, by)| line.trace == Some(*trace) && ours(by))
    }
}

fn has(line: &Line, join: &FieldIs) -> bool {
    line.field(&join.name) == Some(join.value.as_str())
}

fn is_session(by: &Link) -> bool {
    matches!(by, Link::Field(name) if name == SESSION)
}

/// Whether `line`, joined by the field of `by`, is of another session, turn or request than the failure's `joins`.
///
/// `named` are the join fields of the line and of the spans around it; both lists have the innermost value of a field
/// first. A request that made the other one, or was made by it, is no other. A session holds many turns, so a line
/// joined by one must name none that the failure does not share, not even a hidden one.
fn of_another(line: &Line, named: &[FieldIs], by: &Link, joins: &[FieldIs]) -> bool {
    let hidden = |name: &str| {
        let mut fields = line.fields.iter();
        fields.any(|field| field.name == name && matches!(field.value, Shown::Hidden(_)))
    };
    let innermost = |of: &[FieldIs], name: &str| of.iter().find(|join| join.name == name).cloned();
    SCOPES.iter().any(|name| {
        if is_session(by) && hidden(name) {
            return true;
        }
        match (innermost(named, name), innermost(joins, name)) {
            (Some(its), Some(own)) => !named.contains(&own) && !joins.contains(&its),
            (Some(_), None) => is_session(by),
            (None, _) => false,
        }
    })
}

/// The fields of [`JOIN_FIELDS`] that `line` shows a value of.
fn joins_of(line: &Line) -> Vec<FieldIs> {
    let shown = |name: &&str| {
        let value = line.field(name).filter(|value| !value.is_empty())?;
        Some(FieldIs {
            name: (*name).to_owned(),
            value: value.to_owned(),
        })
    };
    JOIN_FIELDS.iter().filter_map(shown).collect()
}

fn join_order(join: &FieldIs) -> Option<usize> {
    JOIN_FIELDS.iter().position(|name| *name == join.name)
}

/// The spans of a scan by id: the one around each and the join fields it has.
#[derive(Default)]
pub(crate) struct Spans {
    known: BTreeMap<[u8; 8], (Option<SpanId>, Vec<FieldIs>)>,
    /// Whether there were more than [`SPANS_MAX`].
    more: bool,
}

impl Spans {
    /// The spans among `lines`.
    pub(crate) fn of<'a>(lines: impl IntoIterator<Item = &'a Line>) -> Self {
        let mut spans = Self::default();
        for line in lines {
            spans.add(line);
        }
        spans
    }

    /// Whether `linked` may be the cause of `error`: trouble surely before it, by the clocks of both PCs, linked by
    /// more than time, that names no other session, turn or request. The spans around both lines name one too.
    pub(crate) fn may_cause(&self, linked: &Linked, error: &Line) -> bool {
        let (named, _) = self.names(&linked.line);
        let (own, _) = self.names(error);
        may_cause(linked, error) && !of_another(&linked.line, &named, &linked.by, &own)
    }

    fn add(&mut self, line: &Line) {
        let Some(span) = line.span else {
            return;
        };
        if self.known.len() < SPANS_MAX || self.known.contains_key(&span.0) {
            self.known.insert(span.0, (line.parent, joins_of(line)));
        } else {
            self.more = true;
        }
    }

    /// The join fields of `line` and of the spans around it, in the order of [`JOIN_FIELDS`], and whether there were
    /// more than [`DEPTH_MAX`] spans.
    ///
    /// A program often gives the id of a request to its span only. The innermost value of a field counts.
    pub(crate) fn joins(&self, line: &Line) -> (Vec<FieldIs>, bool) {
        let (names, deep) = self.names(line);
        let mut found: Vec<FieldIs> = Vec::new();
        for name in names {
            if !found.iter().any(|inner| inner.name == name.name) {
                found.push(name);
            }
        }
        found.sort_by_key(join_order);
        (found, deep)
    }

    /// Every join field of `line` and of the spans around it, from the inside out, and whether there were more than
    /// [`DEPTH_MAX`] spans.
    fn names(&self, line: &Line) -> (Vec<FieldIs>, bool) {
        let mut found = joins_of(line);
        let mut seen: Vec<[u8; 8]> = Vec::new();
        let mut deep = false;
        let mut around = line.parent;
        while let Some(span) = around
            && let Some((parent, joins)) = self.known.get(&span.0)
        {
            // Damaged parents may lead in a circle
            if seen.contains(&span.0) {
                break;
            }
            if seen.len() >= DEPTH_MAX {
                deep = true;
                break;
            }
            seen.push(span.0);
            found.extend(joins.iter().cloned());
            around = *parent;
        }
        (found, deep)
    }
}

/// What tells two lines of one kind apart while it is open which failure they belong to.
#[derive(Default, PartialEq, Eq, PartialOrd, Ord)]
struct Within {
    trace: Option<[u8; 16]>,
    parent: Option<[u8; 8]>,
    /// The join fields and their values, or their shapes.
    joins: Vec<(&'static str, String)>,
    /// Whether it names another session, turn or request than the failure it was gathered for.
    another: bool,
}

impl Within {
    fn of(line: &Line) -> Self {
        let named = |name: &&'static str| {
            let field = line.fields.iter().find(|field| field.name == *name)?;
            match &field.value {
                Shown::Value(text) | Shown::Hidden(text) => Some((*name, text.clone())),
                Shown::Unknown(_) => None,
            }
        };
        Self {
            trace: line.trace.map(|trace| trace.0),
            parent: line.parent.map(|parent| parent.0),
            joins: JOIN_FIELDS.iter().filter_map(named).collect(),
            another: false,
        }
    }
}

/// What the lines folded into one share.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Fold {
    by: Link,
    kind: Kind,
    /// Its run is empty: a program that starts again repeats its lines.
    place: Place,
    within: Within,
    /// The number of a line that folds with no other.
    alone: Option<usize>,
}

/// Lines gathered for failures, the repeats of one folded into the first.
#[derive(Default)]
struct Gathered {
    lines: BTreeMap<Fold, Linked>,
    /// When the failures occurred.
    moments: Vec<Utc>,
    /// How many lines folded with no other so far.
    alone: usize,
    /// Whether there were more than [`GATHERED_MAX`].
    more: bool,
}

impl Gathered {
    fn near(moments: Vec<Utc>) -> Self {
        Self {
            moments,
            ..Self::default()
        }
    }

    /// Adds a line. When there is no room, the weakest half of all lines goes.
    fn add(&mut self, linked: Linked, within: Within, alone: bool) {
        let line = &linked.line;
        // Two decisions of one callsite are not the same decision, nor are two changes
        let alone = alone || matches!(line.target.as_str(), CHANGED_TARGET | DECIDED_TARGET);
        if alone {
            self.alone = self.alone.saturating_add(1);
        }
        let fold = Fold {
            by: linked.by.clone(),
            kind: line.kind(),
            place: Place {
                run: String::new(),
                ..line.place.clone()
            },
            within,
            alone: alone.then_some(self.alone),
        };
        match self.lines.entry(fold) {
            Entry::Occupied(mut first) => fold_into(&mut first.get_mut().line, linked.line),
            Entry::Vacant(room) => {
                room.insert(linked);
            }
        }
        if self.lines.len() > GATHERED_MAX {
            self.more = true;
            self.drop_weakest();
        }
    }

    /// Drops all but [`GATHERED_KEPT`] lines. Errors and warnings stay before all others: one may be the cause.
    fn drop_weakest(&mut self) {
        let mut lines: Vec<(Fold, Linked)> = std::mem::take(&mut self.lines).into_iter().collect();
        lines.sort_by_cached_key(|(_, linked)| (linked.line.level > Level::Warn, rank(linked, &self.moments)));
        lines.truncate(GATHERED_KEPT);
        self.lines = lines.into_iter().collect();
    }

    fn by_time(&self) -> Vec<&Linked> {
        let mut lines: Vec<&Linked> = self.lines.values().collect();
        lines.sort_by_key(|linked| linked.line.at);
        lines
    }
}

/// How often `line` stands for itself, and the last time.
fn times(line: &Line) -> Repeats {
    line.repeats.unwrap_or(Repeats {
        count: Count::new(1),
        last: line.at,
    })
}

/// Folds `line` into `first`; the earlier of the two stands for both.
fn fold_into(first: &mut Line, mut line: Line) {
    if line.at < first.at {
        std::mem::swap(first, &mut line);
    }
    let (one, other) = (times(first), times(&line));
    first.repeats = Some(Repeats {
        count: Count::new(one.count.get().saturating_add(other.count.get())),
        last: one.last.max(other.last),
    });
}

/// Orders lines, the best first: the strongest link, then errors and warnings, then decisions and changes, then the
/// nearest to one of `moments`.
fn rank(linked: &Linked, moments: &[Utc]) -> (u8, u8, u64) {
    let link = match &linked.by {
        Link::Trace => 0,
        Link::Field(_) => 1,
        _ => 2,
    };
    let telling = match linked.line.target.as_str() {
        _ if linked.line.level <= Level::Warn => 0,
        CHANGED_TARGET | DECIDED_TARGET => 1,
        _ => 2,
    };
    let distance = moments.iter().map(|at| linked.line.at.0.abs_diff(at.0)).min();
    (link, telling, distance.unwrap_or(0))
}

/// Keeps the best [`RELATED_MAX`] of `lines`, by time. The gap says how many there were, unless `more` were dropped
/// before.
pub(crate) fn keep_best(lines: &mut Vec<Linked>, more: bool, at: Utc) -> Option<Gap> {
    let total = lines.len();
    lines.sort_by_cached_key(|linked| rank(linked, &[at]));
    lines.truncate(RELATED_MAX);
    lines.sort_by_key(|linked| linked.line.at);
    (more || total > RELATED_MAX).then(|| cut("related lines", lines.len(), (!more).then_some(total)))
}

/// Whether `linked` may have caused `error`: an error or a warning surely before it, linked by more than time.
///
/// A span that is still open at the error holds it and is no cause. The clocks of two PCs differ, so a line of
/// another PC counts only when it is further away than both times may be off.
fn may_cause(linked: &Linked, error: &Line) -> bool {
    let line = &linked.line;
    let elapsed = line.elapsed.map_or(0, |elapsed| elapsed.get());
    let before = error.at.0.saturating_sub(line.at.0.saturating_add_unsigned(elapsed));
    let unsure = if line.place.host == error.place.host {
        Some(0)
    } else {
        let both = line.error.zip(error.error);
        both.map(|(its, own)| its.get().saturating_add(own.get()))
    };
    matches!(linked.by, Link::Trace | Link::Field(_))
        && line.level <= Level::Warn
        && unsure.is_some_and(|unsure| u64::try_from(before).is_ok_and(|before| before > unsure))
}

/// The cause a field of `error` names, whole, or the shape of a hidden one.
fn named(error: &Line) -> Option<String> {
    let shown = CAUSE_FIELDS.iter().find_map(|name| {
        let text = error.field(name)?.trim();
        // `error=true` says that something failed, not why
        let says = !matches!(text, "" | "true" | "false");
        says.then(|| last_cause(text).unwrap_or(text).to_owned())
    });
    let hidden = || {
        CAUSE_FIELDS.iter().find_map(|name| {
            let field = error.fields.iter().find(|field| field.name == *name)?;
            match &field.value {
                Shown::Hidden(shape) => Some(shape.clone()),
                _ => None,
            }
        })
    };
    shown.or_else(hidden)
}

/// The cause a message ends in: `disk full` of `mailer: the letter was not kept: disk full`. Words that stand alone
/// before a colon name who speaks, so what follows them is the message.
fn message_end(message: &str) -> Option<&str> {
    if let Some(last) = last_cause(message) {
        return Some(last);
    }
    let mut said = message.trim();
    while let Some((head, rest)) = said.split_once(": ") {
        if head.contains(char::is_whitespace) {
            break;
        }
        said = rest;
    }
    let last = last_part(said);
    (last.len() < said.len()).then_some(last)
}

/// The last part of the error chain `a: b: c`, the whole text when it is none. A part without a word, such as a
/// status, stays with the one before it, and a colon inside quotes or brackets parts nothing.
fn last_part(text: &str) -> &str {
    let text = text.trim();
    text.rmatch_indices(": ")
        .filter_map(|(at, colon)| text.get(at..)?.strip_prefix(colon))
        .map(str::trim)
        .find(|part| part.chars().any(char::is_alphabetic) && is_closed(part))
        .unwrap_or(text)
}

/// Whether `part` closes no bracket or quote that was opened before it.
fn is_closed(part: &str) -> bool {
    let count = |c: char| part.matches(c).count();
    let brackets = [('(', ')'), ('[', ']'), ('{', '}')];
    count('"').is_multiple_of(2) && brackets.iter().all(|(open, close)| count(*close) <= count(*open))
}

/// The last cause of a text that lists its causes in lines.
///
/// They follow a line `Caused by:`, numbered or not, or each has a line `caused by: b` of its own.
fn last_cause(text: &str) -> Option<&str> {
    let mut last = None;
    let mut listed = false;
    let mut numbers = false;
    for line in text.lines().map(str::trim) {
        if let Some(cause) = after_caused_by(line) {
            listed = cause.is_empty();
            last = Some(cause).filter(|cause| !cause.is_empty()).or(last);
        } else if listed && line.is_empty() {
            // An empty line ends the list; one before the list is no end
            listed = last.is_none();
        } else if listed && let Some(cause) = numbered(line) {
            numbers = true;
            last = Some(cause);
        } else if listed && !numbers {
            last = Some(line);
        }
    }
    last
}

/// What follows `caused by:` at the beginning of `line`, whatever its case.
fn after_caused_by(line: &str) -> Option<&str> {
    const SAID: &str = "caused by:";
    let (head, rest) = line.split_at_checked(SAID.len())?;
    head.eq_ignore_ascii_case(SAID).then(|| rest.trim())
}

/// The cause of a line `1: b`.
fn numbered(line: &str) -> Option<&str> {
    let (number, cause) = line.split_once(": ")?;
    let is_number = !number.is_empty() && number.chars().all(|c| c.is_ascii_digit());
    is_number.then(|| cause.trim())
}

#[cfg(test)]
mod tests {
    use logweaver_answer::{Field, Limits, Sight, SourceKind, Wanted};

    use super::*;
    use crate::ask::ask;
    use crate::fakes::{FakeSource, as_span, in_trace, line, with_field};

    fn failed(message: &str) -> Line {
        line(100, "mailer", Level::Error, message)
    }

    fn linked(line: Line, by: Link) -> Linked {
        Linked { line, by }
    }

    fn by_name(text: &str) -> Cause {
        Cause::Named(text.to_owned())
    }

    fn hidden(mut line: Line, name: &str, shape: &str) -> Line {
        line.fields.push(Field {
            name: name.to_owned(),
            value: Shown::Hidden(shape.to_owned()),
        });
        line
    }

    #[test]
    fn a_cause_field_is_given_whole() {
        for (text, given) in [
            ("disk full", "disk full"),
            ("hook: permission denied", "hook: permission denied"),
            ("  spaces around: disk full  ", "spaces around: disk full"),
        ] {
            let error = with_field(failed("the letter was not kept"), "error", text);
            assert_eq!(cause(&error, &[]), by_name(given), "{text}");
        }
    }

    #[test]
    fn a_message_gives_the_last_part_of_its_chain() {
        for (text, last) in [
            ("not kept: not written: disk full", "disk full"),
            ("not kept: the login ended: 401", "the login ended: 401"),
            ("not read: bad header \"a: b\"", "bad header \"a: b\""),
            ("not read: {\"a\": \"b\"}", "{\"a\": \"b\"}"),
        ] {
            assert_eq!(cause(&failed(text), &[]), by_name(last), "{text}");
        }
    }

    #[test]
    fn linked_trouble_says_more_than_the_end_of_a_message() {
        let error = failed("cannot open: /var/lib/mailer");
        let detached = linked(line(10, "mailer", Level::Error, "disk detached"), Link::Trace);
        assert_eq!(
            cause(&error, std::slice::from_ref(&detached)),
            Cause::Earlier(detached.clone())
        );
        assert_eq!(cause(&error, &[]), by_name("/var/lib/mailer"));
        let error = with_field(error, "cause", "no such folder");
        assert_eq!(
            cause(&error, &[detached]),
            by_name("no such folder"),
            "its own field says most"
        );
    }

    #[test]
    fn a_line_of_another_pc_is_before_only_when_the_clocks_are_sure() {
        let mut error = failed("failed");
        error.error = Some(Nanos::new(20));
        let mut far = line(50, "backupd", Level::Warn, "slow");
        for (off, counts) in [(Some(29), true), (Some(30), false), (None, false)] {
            far.error = off.map(Nanos::new);
            far.place.host = "south".to_owned();
            let there = linked(far.clone(), Link::Trace);
            assert_eq!(may_cause(&there, &error), counts, "another clock, off by {off:?}");
            far.place.host = "north".to_owned();
            let here = linked(far.clone(), Link::Trace);
            assert!(may_cause(&here, &error), "one clock orders its own lines");
        }
        error.error = None;
        far.error = Some(Nanos::new(0));
        far.place.host = "south".to_owned();
        assert!(
            !may_cause(&linked(far, Link::Trace), &error),
            "the error's time is not sure"
        );
    }

    #[test]
    fn a_line_in_the_span_of_another_turn_may_not_cause() {
        let turn = |span, value| {
            let line = line(10, "mailer", Level::Info, "turn");
            in_trace(as_span(with_field(line, "turn", value), span, Nanos::new(0), None), 1)
        };
        let lines = [turn(1, "8"), turn(2, "9")];
        let mut error = in_trace(failed("failed"), 1);
        error.parent = Some(SpanId([2; 8]));
        let mut slow = in_trace(line(50, "backupd", Level::Warn, "slow"), 1);
        for (parent, counts) in [(Some(1), false), (Some(2), true), (None, true)] {
            slow.parent = parent.map(|parent| SpanId([parent; 8]));
            let slow = linked(slow.clone(), Link::Trace);
            assert_eq!(Spans::of(&lines).may_cause(&slow, &error), counts, "in {parent:?}");
        }
        let mut there = linked(slow, Link::Trace);
        there.line.place.host = "south".to_owned();
        there.line.error = Some(Nanos::new(60));
        assert!(!Spans::of(&lines).may_cause(&there, &error), "its clock is not sure");
    }

    #[test]
    fn a_count_of_hidden_texts_says_that_they_may_differ() {
        let entry = |at, text: &str| {
            let mut entry = line(at, "mailer", Level::Error, text);
            entry.place.source = SourceKind::Journal;
            entry
        };
        let gaps = |lines: Vec<Line>| {
            let source = FakeSource::new(lines);
            let desk = Desk {
                host: "north",
                sources: &[&source],
                sight: Sight::Plain,
                now: Utc(100),
            };
            let question = Question {
                window: around(Utc(50), Nanos::new(50), Nanos::new(50)),
                at: None,
                about: About::default(),
                wanted: Wanted::Errors,
                limits: Limits::default(),
            };
            ask(desk, &question).gaps
        };
        let hidden = "<text, 6 bytes>";
        assert_eq!(gaps(vec![entry(1, hidden), entry(2, hidden)]), [mixed()]);
        assert_eq!(gaps(vec![entry(1, hidden)]), [], "one text is one kind");
    }

    #[test]
    fn listed_causes_give_the_last() {
        for text in [
            "not kept\n\nCaused by:\n    0: not written\n    1: disk full\n\nStack backtrace:\n   0: main",
            "not kept\n\nCaused by:\n    disk full",
            "not kept\ncaused by: not written\ncaused by: disk full\nand more",
        ] {
            let error = with_field(failed("the letter was not kept"), "cause", text);
            assert_eq!(cause(&error, &[]), by_name("disk full"), "in a field: {text}");
            assert_eq!(
                cause(&failed(text), &[]),
                by_name("disk full"),
                "in the message: {text}"
            );
        }
        assert_eq!(last_cause("not kept\n\nCaused by:\n"), None, "a list without a cause");
    }

    #[test]
    fn the_first_cause_field_with_a_text_counts() {
        let error = with_field(with_field(failed("failed"), "reason", "late"), "cause", "disk full");
        assert_eq!(cause(&error, &[]), by_name("disk full"), "in the order of CAUSE_FIELDS");
        let error = with_field(with_field(failed("failed"), "error", "true"), "reason", "late");
        assert_eq!(cause(&error, &[]), by_name("late"), "`error=true` names nothing");
        assert_eq!(
            cause(&with_field(failed("failed"), "error", " "), &[]),
            Cause::NotLogged
        );
    }

    #[test]
    fn a_message_names_a_cause_only_at_its_end() {
        for (message, last) in [
            ("the letter was not kept: disk full", Some("disk full")),
            ("mailer: the letter was not kept: disk full", Some("disk full")),
            ("mailer: the letter was not kept", None),
            ("the letter was not kept", None),
            ("status 7: 503", None),
            ("", None),
        ] {
            let expected = last.map_or(Cause::NotLogged, by_name);
            assert_eq!(cause(&failed(message), &[]), expected, "{message}");
        }
    }

    #[test]
    fn a_hidden_cause_reads_as_its_shape() {
        let error = hidden(failed("failed"), "cause", "<text, 9 bytes>");
        assert_eq!(cause(&error, &[]), by_name("<text, 9 bytes>"));
        let shown = with_field(error, "reason", "late");
        assert_eq!(cause(&shown, &[]), by_name("late"), "a shown cause says more");
    }

    #[test]
    fn the_earliest_linked_trouble_is_the_cause() {
        let warned = linked(line(20, "backupd", Level::Warn, "disk nearly full"), Link::Trace);
        let earlier = linked(
            line(10, "backupd", Level::Error, "no room"),
            Link::Field("turn".to_owned()),
        );
        let told = linked(line(5, "backupd", Level::Info, "began"), Link::Trace);
        let error = failed("failed");
        assert_eq!(
            cause(&error, &[told.clone(), warned, earlier.clone()]),
            Cause::Earlier(earlier)
        );
        assert_eq!(cause(&error, &[told]), Cause::NotLogged, "an info line is no trouble");
        assert_eq!(cause(&error, &[]), Cause::NotLogged, "nothing says it");
    }

    #[test]
    fn time_alone_and_later_lines_never_cause() {
        let near = linked(line(99, "backupd", Level::Error, "no room"), Link::Time);
        let same_moment = linked(line(100, "backupd", Level::Error, "no room"), Link::Trace);
        let later = linked(line(101, "backupd", Level::Error, "gave up"), Link::Trace);
        assert_eq!(cause(&failed("failed"), &[near, same_moment, later]), Cause::NotLogged);
    }

    #[test]
    fn a_span_around_the_error_is_no_cause() {
        let request = line(10, "mailer", Level::Warn, "request");
        let open = linked(as_span(request.clone(), 1, Nanos::new(200), None), Link::Trace);
        let over = linked(as_span(request, 2, Nanos::new(20), None), Link::Trace);
        assert_eq!(cause(&failed("failed"), std::slice::from_ref(&open)), Cause::NotLogged);
        assert_eq!(cause(&failed("failed"), &[open, over.clone()]), Cause::Earlier(over));
    }

    #[test]
    fn a_unit_result_is_the_last_resort() {
        let mut error = with_field(failed("mailer.service: Failed with result."), "unit_result", "oom-kill");
        assert_eq!(
            cause(&error, &[]),
            Cause::NotLogged,
            "a program's own field of that name"
        );
        error.target = SYSTEMD_TARGET.to_owned();
        error.place.source = SourceKind::Journal;
        assert_eq!(cause(&error, &[]), by_name("oom-kill"));
        let earlier = linked(line(1, "backupd", Level::Error, "no room"), Link::Trace);
        assert_eq!(
            cause(&error, std::slice::from_ref(&earlier)),
            Cause::Earlier(earlier),
            "a linked line says more"
        );
        error.message = "Failed to start mailer.service - Letters: all of them.".to_owned();
        assert_eq!(cause(&error, &[]), by_name("oom-kill"), "a description is no cause");
    }

    #[test]
    fn a_span_gives_its_join_fields_to_the_lines_in_it() {
        let mut spans = Spans::default();
        let outer = with_field(line(1, "mailer", Level::Info, "session"), "session", "s1");
        let outer = with_field(outer, "turn", "8");
        spans.add(&as_span(outer, 1, Nanos::new(9), None));
        let inner = with_field(line(2, "mailer", Level::Info, "turn"), "turn", "9");
        spans.add(&as_span(inner, 2, Nanos::new(5), Some(1)));
        let mut error = in_trace(failed("failed"), 1);
        error.parent = Some(SpanId([2; 8]));
        let joins: Vec<(String, String)> = spans.joins(&error).0.into_iter().map(|j| (j.name, j.value)).collect();
        let expected = [("turn", "9"), ("session", "s1")].map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(joins, expected, "the innermost value of each");
    }

    #[test]
    fn spans_in_a_circle_end() {
        let mut spans = Spans::default();
        spans.add(&as_span(failed("a"), 1, Nanos::new(9), Some(2)));
        spans.add(&as_span(failed("b"), 2, Nanos::new(9), Some(1)));
        let mut error = failed("failed");
        error.parent = Some(SpanId([1; 8]));
        assert_eq!(spans.joins(&error), (Vec::new(), false), "damaged parents lead nowhere");
    }

    #[test]
    fn spans_past_a_limit_are_told() {
        let mut spans = Spans::default();
        let mut error = failed("failed");
        error.parent = Some(SpanId([1; 8]));
        for span in 1..=64 {
            spans.add(&as_span(failed("in"), span, Nanos::new(9), Some(span + 1)));
        }
        assert!(!spans.joins(&error).1, "as many as may be");
        spans.add(&as_span(failed("in"), 65, Nanos::new(9), None));
        assert!(spans.joins(&error).1, "one more");

        let mut spans = Spans::default();
        for id in (0_u64..).take(SPANS_MAX) {
            let mut span = failed("in");
            span.span = Some(SpanId(id.to_be_bytes()));
            spans.add(&span);
        }
        assert!(!spans.more, "as many as may be");
        spans.add(&as_span(failed("in"), 255, Nanos::new(9), None));
        assert!(spans.more, "one more");
    }

    fn gather(gathered: &mut Gathered, line: Line, by: Link) {
        gathered.add(linked(line, by), Within::default(), false);
    }

    fn given(gathered: Gathered, at: i64) -> (Vec<Linked>, Option<Gap>) {
        let mut lines = gathered.lines.into_values().collect();
        let gap = keep_best(&mut lines, gathered.more, Utc(at));
        (lines, gap)
    }

    #[test]
    fn repeats_fold_over_restarts_and_decisions_do_not() {
        let mut gathered = Gathered::default();
        for at in 0..60 {
            let mut retry = line(at, "mailer", Level::Warn, "retry");
            retry.place.run = format!("{at}");
            gather(&mut gathered, retry, Link::Trace);
        }
        for reason in ["off", "late"] {
            let mut decided = with_field(line(70, "mailer", Level::Info, "decided"), "reason", reason);
            decided.target = DECIDED_TARGET.to_owned();
            gather(&mut gathered, decided, Link::Trace);
        }
        let (lines, gap) = given(gathered, 100);
        assert_eq!(lines.len(), 3, "one warning and both decisions");
        let retry = &lines.first().unwrap().line;
        let repeats = retry.repeats.unwrap();
        assert_eq!((retry.at, repeats.count.get(), repeats.last), (Utc(0), 60, Utc(59)));
        assert_eq!(gap, None, "nothing was cut");
    }

    #[test]
    fn a_fold_adds_the_repeats_of_both_and_keeps_the_first() {
        let mut first = line(5, "mailer", Level::Warn, "retry");
        fold_into(&mut first, line(9, "mailer", Level::Warn, "retry"));
        let mut other = line(2, "mailer", Level::Warn, "retry");
        fold_into(&mut other, line(3, "mailer", Level::Warn, "retry"));
        fold_into(&mut first, other);
        let repeats = first.repeats.unwrap();
        assert_eq!((first.at, repeats.count.get(), repeats.last), (Utc(2), 4, Utc(9)));
    }

    #[test]
    fn the_strongest_links_and_the_trouble_are_kept() {
        let mut gathered = Gathered::default();
        gather(&mut gathered, line(1, "mailer", Level::Warn, "far"), Link::Trace);
        for at in 0..150 {
            let joined = line(at, "mailer", Level::Error, &format!("joined {at}"));
            gather(&mut gathered, joined, Link::Field("turn".to_owned()));
            let step = line(at, "mailer", Level::Info, &format!("step {at}"));
            gather(&mut gathered, step, Link::Trace);
        }
        let (lines, gap) = given(gathered, 149);
        assert_eq!(gap, Some(cut("related lines", RELATED_MAX, Some(301))));
        assert!(
            lines.iter().all(|l| l.by == Link::Trace),
            "a field pushes no line of the trace out"
        );
        assert_eq!(lines.first().unwrap().line.message, "far", "a warning stays");
        assert!(lines.is_sorted_by_key(|l| l.line.at), "given by time");
    }

    #[test]
    fn trouble_outlasts_any_number_of_other_lines() {
        let mut gathered = Gathered::near(vec![Utc(9000)]);
        gather(
            &mut gathered,
            line(0, "backupd", Level::Warn, "early"),
            Link::Field("turn".to_owned()),
        );
        for at in 1..5000 {
            let mut decided = line(at, "mailer", Level::Info, "decided");
            decided.target = DECIDED_TARGET.to_owned();
            gather(&mut gathered, decided, Link::Trace);
        }
        gather(&mut gathered, line(5000, "mailer", Level::Warn, "late"), Link::Trace);
        assert!(gathered.lines.len() <= GATHERED_MAX);
        let by_time = gathered.by_time();
        assert_eq!(by_time.first().unwrap().line.message, "early");
        assert_eq!(by_time.last().unwrap().line.message, "late");
        let (_, gap) = given(gathered, 9000);
        assert_eq!(
            gap,
            Some(cut("related lines", RELATED_MAX, None)),
            "how many there were is not known"
        );
    }
}
