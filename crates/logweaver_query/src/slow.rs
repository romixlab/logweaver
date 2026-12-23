//! The slowest requests and where their time went.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::ControlFlow;

use exact_units::{Count, Nanos};
use logweaver_answer::{About, Answer, Gap, Kind, Line, Order, Place, Question, Share, Slow, Utc, Window};
use logweaver_core::SpanId;

use crate::ask::Desk;
use crate::source::Scan;

/// Requests kept while the logs are read, whatever the question's limit.
const REQUESTS_MAX: usize = 10_000;

/// Spans held at once, to share out the time of requests.
const SPANS_MAX: usize = 200_000;

/// Span ids remembered to tell a span whose parent was read from one whose parent is not in the logs.
const SEEN_MAX: usize = 1_000_000;

/// Steps from a span up to its caller at most; a deeper one counts as the caller's own time.
const STEPS_MAX: usize = 1_000;

/// How far the clocks of two PCs may differ for a span to be found with its request.
const CLOCKS_APART: Nanos<i64> = Nanos::new(1_000_000_000);

/// Fills the longest spans without a parent in the window, the slowest first, each with its [`shares`].
///
/// A span whose parent the logs of the window do not hold counts as one without, so one whose caller began before the
/// window is a request too. The logs are read for the requests the question's filter lets through, then for the spans
/// of those, in every program and without the filter. The first reading does for both when nothing is filtered, no
/// request outlasts the window and there are at most [`SPANS_MAX`] spans.
///
/// The [`REQUESTS_MAX`] longest are looked at whatever the question's limit, since the second reading may find the
/// callers of many. Past [`SPANS_MAX`] the spans of the shortest requests go first; such a request is given without
/// shares. Each limit that cuts is named. Beyond [`SEEN_MAX`] the first reading keeps more spans than are requests,
/// and the second sorts them out.
pub(crate) fn slow(desk: Desk<'_>, question: &Question, answer: &mut Answer) {
    let given_max = usize::try_from(question.limits.given_max.get()).unwrap_or(usize::MAX);
    let found = requests(desk, question, answer);
    let (first, called) = (found.first.count, found.called.count);
    let requests = by_length(found.first.lines, found.called.lines);
    let mut kept = Kept::new(&requests, SPANS_MAX);
    let last = requests.iter().map(end).max().map(|end| end.min(desk.now));
    match found.spans {
        Some(spans) if last.is_none_or(|last| last <= question.window.to) => {
            for line in spans {
                kept.offer(line);
            }
        }
        _ => read_spans(desk, question, &requests, &mut kept, answer),
    }
    let given = kept.given(given_max);
    let total = first.saturating_add(given.called);
    let count = |len: usize| Count::new(u64::try_from(len).unwrap_or(u64::MAX));
    if total > given.slow.len() {
        // A list shorter than was asked for is not helped by a higher limit, so the cut is one of reading
        let what = if given.slow.len() < given_max {
            "slow requests read"
        } else {
            "slow requests"
        };
        answer.gaps.push(Gap::Cut {
            what: what.to_owned(),
            given: count(given.slow.len()),
            // Those not looked at may be requests or not
            of: (called <= REQUESTS_MAX).then(|| count(total)),
        });
    }
    if called > REQUESTS_MAX {
        answer.gaps.push(Gap::Cut {
            what: "spans with an unknown caller read".to_owned(),
            given: count(REQUESTS_MAX),
            of: Some(count(called)),
        });
    }
    if given.unshared > 0 {
        answer.gaps.push(Gap::Unreadable {
            what: format!("where the time of {} of the slow requests went", given.unshared),
            why: format!("no more than {SPANS_MAX} spans are held at once"),
        });
    }
    answer.slow = given.slow;
}

/// When the span `line` ended.
fn end(line: &Line) -> Utc {
    let elapsed = line.elapsed.map_or(0, Nanos::get);
    Utc(line.at.0.saturating_add_unsigned(elapsed))
}

/// Spans by length, then the earlier the greater; the number keeps two alike apart.
type ByLength = BTreeMap<(u64, Reverse<(Utc, usize)>), Line>;

/// The longest spans of those offered, and how many there were.
#[derive(Default)]
struct Longest {
    lines: ByLength,
    count: usize,
}

impl Longest {
    fn offer(&mut self, line: &Line, elapsed: Nanos<u64>) {
        self.count = self.count.saturating_add(1);
        let key = (elapsed.get(), Reverse((line.at, self.count)));
        if self.lines.len() >= REQUESTS_MAX {
            if self.lines.first_key_value().is_some_and(|(least, _)| key < *least) {
                return;
            }
            self.lines.pop_first();
        }
        self.lines.insert(key, line.clone());
    }
}

/// The spans that may be requests, as the first reading finds them.
struct Requests {
    /// Those without a parent.
    first: Longest,
    /// Those whose parent was not read before them: it may be in another log, or in none.
    called: Longest,
    /// All spans of the window and [`CLOCKS_APART`] around it; `None` when the question filters or they are too many.
    spans: Option<Vec<Line>>,
}

/// The filter that lets through all spans of the requests `about` lets through.
fn of_requests(about: &About) -> About {
    About {
        trace: about.trace,
        ..About::default()
    }
}

/// `window` with [`CLOCKS_APART`] on each side.
fn widened(window: Window) -> Window {
    Window {
        from: Utc(window.from.0.saturating_sub(CLOCKS_APART.get())),
        to: Utc(window.to.0.saturating_add(CLOCKS_APART.get())),
    }
}

fn requests(desk: Desk<'_>, question: &Question, answer: &mut Answer) -> Requests {
    let unfiltered = question.about == of_requests(&question.about);
    let scan = Scan {
        window: if unfiltered {
            widened(question.window)
        } else {
            question.window
        },
        about: &question.about,
        sight: desk.sight,
        order: Order::Oldest,
        read_max: question.limits.read_max,
    };
    let mut found = Requests {
        first: Longest::default(),
        called: Longest::default(),
        spans: unfiltered.then(Vec::new),
    };
    let mut seen: BTreeSet<[u8; 8]> = BTreeSet::new();
    for source in desk.sources.iter().filter(|source| source.has_links()) {
        let gaps = source.scan(scan, &mut |line| {
            let Some(elapsed) = line.elapsed else {
                return ControlFlow::Continue(());
            };
            if let Some(SpanId(id)) = line.span
                && seen.len() < SEEN_MAX
            {
                seen.insert(id);
            }
            if question.window.holds(line.at) {
                match line.parent {
                    None => found.first.offer(&line, elapsed),
                    Some(SpanId(parent)) if !seen.contains(&parent) => found.called.offer(&line, elapsed),
                    Some(_) => {}
                }
            }
            if found.spans.as_ref().is_some_and(|spans| spans.len() >= SPANS_MAX) {
                found.spans = None;
            }
            if let Some(spans) = &mut found.spans {
                spans.push(line);
            }
            ControlFlow::Continue(())
        });
        answer.gaps.extend(gaps);
    }
    found
}

/// The lines of both, the longest first, the earlier of two alike first.
fn by_length(first: ByLength, called: ByLength) -> Vec<Line> {
    let mut all: Vec<Line> = first.into_values().chain(called.into_values()).collect();
    all.sort_by_key(|line| (Reverse(line.elapsed.map(Nanos::get)), line.at));
    all
}

/// What the spans of one request share: their trace, else the run they are in.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Trace([u8; 16]),
    Run(Place),
}

impl Group {
    fn of(line: &Line) -> Self {
        match line.trace {
            Some(trace) => Self::Trace(trace.0),
            None => Self::Run(line.place.clone()),
        }
    }
}

/// What is held of a group.
#[derive(Default)]
struct Held {
    /// Its requests by their places among all; the longest is the first.
    requests: BTreeSet<usize>,
    /// The parents that were not read yet, each with the requests it would be the caller of.
    callers: BTreeMap<[u8; 8], Vec<usize>>,
    /// Its spans were too many, so none is held.
    cut: bool,
    spans: Vec<Line>,
    /// The spans each span called, by their places in `spans`.
    called: BTreeMap<[u8; 8], Vec<usize>>,
}

impl Held {
    fn push(&mut self, line: Line) {
        if let Some(SpanId(parent)) = line.parent {
            self.called.entry(parent).or_default().push(self.spans.len());
        }
        self.spans.push(line);
    }

    /// The spans to share the time of `request` among: its whole trace, or without one those called under it.
    ///
    /// A run without traces may hold many requests; each looks at its own spans alone.
    fn of(&self, request: &Line) -> Cow<'_, [Line]> {
        if request.trace.is_some() {
            return Cow::Borrowed(&self.spans);
        }
        let mut under = Vec::new();
        let mut seen = BTreeSet::new();
        let mut open: Vec<[u8; 8]> = request.span.iter().map(|span| span.0).collect();
        while let Some(id) = open.pop() {
            if !seen.insert(id) {
                continue;
            }
            for at in self.called.get(&id).into_iter().flatten() {
                if let Some(span) = self.spans.get(*at) {
                    open.extend(span.span.map(|span| span.0));
                    under.push(span.clone());
                }
            }
        }
        Cow::Owned(under)
    }
}

/// The requests in question, the longest first, and the spans held to share out their time.
struct Kept<'a> {
    requests: &'a [Line],
    groups: BTreeMap<Group, Held>,
    /// The groups whose spans are held, by the place of their longest request.
    order: BTreeMap<usize, Group>,
    /// Spans held in all groups.
    held: usize,
    held_max: usize,
}

/// What [`Kept::given`] gives.
struct Given {
    slow: Vec<Slow>,
    /// How many requests have a parent that no log holds, those not given too.
    called: usize,
    /// How many of the requests given lack their shares.
    unshared: usize,
}

impl<'a> Kept<'a> {
    fn new(requests: &'a [Line], held_max: usize) -> Self {
        let mut groups: BTreeMap<Group, Held> = BTreeMap::new();
        for (at, line) in requests.iter().enumerate() {
            let held = groups.entry(Group::of(line)).or_default();
            held.requests.insert(at);
            if let Some(SpanId(parent)) = line.parent {
                held.callers.entry(parent).or_default().push(at);
            }
        }
        let first = |(group, held): (&Group, &Held)| Some((*held.requests.first()?, group.clone()));
        Self {
            requests,
            order: groups.iter().filter_map(first).collect(),
            groups,
            held: 0,
            held_max,
        }
    }

    /// Takes a span read: it may be the caller of what looked like a request, and have a part of a request's time.
    fn offer(&mut self, line: Line) {
        let group = Group::of(&line);
        let Some(held) = self.groups.get_mut(&group) else {
            return;
        };
        if let Some(called) = line.span.and_then(|SpanId(id)| held.callers.remove(&id)) {
            for at in called {
                held.requests.remove(&at);
                self.order.remove(&at);
            }
            let Some(first) = held.requests.first() else {
                self.held = self.held.saturating_sub(held.spans.len());
                self.groups.remove(&group);
                return;
            };
            if !held.cut {
                self.order.insert(*first, group);
            }
        }
        if held.cut {
            return;
        }
        held.push(line);
        self.held = self.held.saturating_add(1);
        while self.held > self.held_max
            && let Some((_, group)) = self.order.pop_last()
        {
            if let Some(held) = self.groups.get_mut(&group) {
                self.held = self.held.saturating_sub(held.spans.len());
                held.cut = true;
                held.spans = Vec::new();
                held.called = BTreeMap::new();
            }
        }
    }

    /// The `max` longest requests of those whose caller was not found.
    fn given(self, max: usize) -> Given {
        let of_all: BTreeMap<usize, &Held> = self
            .groups
            .values()
            .flat_map(|held| held.requests.iter().map(move |at| (*at, held)))
            .collect();
        let mut given = Given {
            slow: Vec::new(),
            called: 0,
            unshared: 0,
        };
        for (at, held) in of_all {
            let Some(line) = self.requests.get(at) else {
                continue;
            };
            if line.parent.is_some() {
                given.called = given.called.saturating_add(1);
            }
            if given.slow.len() >= max {
                continue;
            }
            let shares = if held.cut {
                given.unshared = given.unshared.saturating_add(1);
                Vec::new()
            } else {
                shares(line, &held.of(line))
            };
            given.slow.push(Slow {
                line: line.clone(),
                shares,
            });
        }
        given
    }
}

/// Reads the spans that share a trace or a run with `requests`, from every program, into `kept`.
///
/// Gaps the first reading has told are not told again.
fn read_spans(desk: Desk<'_>, question: &Question, requests: &[Line], kept: &mut Kept<'_>, answer: &mut Answer) {
    let Some(to) = requests.iter().map(end).max() else {
        return;
    };
    // A caller may have begun at any time before what it called
    let from = if requests.iter().any(|line| line.parent.is_some()) {
        question.window.from
    } else {
        let first = requests.iter().map(|line| line.at).min();
        first.unwrap_or(question.window.from)
    };
    let about = of_requests(&question.about);
    let scan = Scan {
        window: widened(Window { from, to }),
        about: &about,
        sight: desk.sight,
        order: Order::Oldest,
        read_max: question.limits.read_max,
    };
    let mut gaps = Vec::new();
    for source in desk.sources.iter().filter(|source| source.has_links()) {
        gaps.extend(source.scan(scan, &mut |line| {
            if line.elapsed.is_some() {
                kept.offer(line);
            }
            ControlFlow::Continue(())
        }));
    }
    gaps.retain(|gap| !answer.gaps.iter().any(|told| is_told(told, gap)));
    answer.gaps.extend(gaps);
}

/// Whether `told` says what `gap` says. The two windows differ, so the counts of one loss may too.
fn is_told(told: &Gap, gap: &Gap) -> bool {
    match (told, gap) {
        (
            Gap::Lost { place, by, .. },
            Gap::Lost {
                place: other, by: same, ..
            },
        ) => place == other && by == same,
        _ => told == gap,
    }
}

/// Where the time of `request` went among `spans`, those of its trace in every program.
///
/// Each moment is given to the innermost span open then. The time a caller's span is open around a span of another
/// process, before and after it, is the way between them: a share without a kind, at the place of the process called.
///
/// Of spans open side by side the one that started last has the moment. A span counts from the start of `request` to
/// its end, whatever its own clock says, so the shares add up to its time. A span whose parent is not among `spans`
/// counts as called by `request` itself, one of another request not at all.
pub fn shares(request: &Line, spans: &[Line]) -> Vec<Share> {
    let tree = Tree::new(request, spans);
    let stretches = tree.stretches();
    let mut shares: BTreeMap<(Option<Kind>, &Place), u64> = BTreeMap::new();
    for (at, stretch) in stretches.iter().enumerate() {
        let next = at.checked_add(1).and_then(|next| stretches.get(next));
        let previous = at.checked_sub(1).and_then(|previous| stretches.get(previous));
        let mut around = [next, previous].into_iter().flatten();
        let way = around.find_map(|other| tree.called(stretch.owner, other.owner));
        let key = match (way, tree.spans.get(stretch.owner)) {
            (Some(place), _) => (None, place),
            (None, Some(span)) => (Some(span.line.kind()), &span.line.place),
            (None, None) => continue,
        };
        let share = shares.entry(key).or_default();
        *share = share.saturating_add(stretch.elapsed);
    }
    let mut shares: Vec<Share> = shares
        .into_iter()
        .map(|((kind, place), elapsed)| Share {
            kind,
            place: place.clone(),
            elapsed: Nanos::new(elapsed),
        })
        .collect();
    shares.sort_by_key(|share| Reverse(share.elapsed.get()));
    shares
}

/// A span of a request: when it was open, from the request's start, and who called it.
struct Span<'a> {
    line: &'a Line,
    from: u64,
    to: u64,
    caller: Caller,
    /// Steps down from the request; `None` for a span of another request.
    depth: Option<usize>,
}

/// Who called a span.
#[derive(Clone, Copy)]
enum Caller {
    /// The span at this place of the tree.
    Span(usize),
    /// One that was not read.
    Unread,
    /// None: it is a request itself.
    Nobody,
}

/// A stretch of a request's time and the span that has it.
struct Stretch {
    owner: usize,
    elapsed: u64,
}

/// The spans of a request, the request itself first.
struct Tree<'a> {
    spans: Vec<Span<'a>>,
}

impl<'a> Tree<'a> {
    fn new(request: &'a Line, spans: &'a [Line]) -> Self {
        let whole = request.elapsed.map_or(0, Nanos::get);
        let itself = |line: &Line| line == request || (line.span.is_some() && line.span == request.span);
        let others = spans.iter().filter(|line| line.trace == request.trace && !itself(line));
        let lines: Vec<&Line> = std::iter::once(request).chain(others).collect();
        let mut ids: BTreeMap<[u8; 8], usize> = BTreeMap::new();
        for (at, line) in lines.iter().enumerate() {
            if let Some(SpanId(id)) = line.span {
                ids.entry(id).or_insert(at);
            }
        }
        let spans = lines.into_iter().map(|line| {
            let from = i128::from(line.at.0).saturating_sub(i128::from(request.at.0));
            let to = from.saturating_add(i128::from(line.elapsed.map_or(0, Nanos::get)));
            let within = |at: i128| u64::try_from(at.clamp(0, i128::from(whole))).unwrap_or(whole);
            let caller = match line.parent {
                None => Caller::Nobody,
                Some(SpanId(parent)) => match ids.get(&parent) {
                    Some(at) => Caller::Span(*at),
                    // Without a trace nothing says that it belongs to this request
                    None if request.trace.is_none() => Caller::Nobody,
                    None => Caller::Unread,
                },
            };
            Span {
                line,
                from: within(from),
                to: within(to),
                caller,
                depth: None,
            }
        });
        let mut tree = Self { spans: spans.collect() };
        tree.set_depths();
        tree
    }

    /// Finds how deep each span lies. Callers that call each other in a circle belong to no request.
    fn set_depths(&mut self) {
        if let Some(request) = self.spans.first_mut() {
            request.depth = Some(0);
            request.caller = Caller::Nobody;
        }
        let mut walked = vec![false; self.spans.len()];
        for start in 1..self.spans.len() {
            let mut path = Vec::new();
            let mut at = start;
            let mut depth = loop {
                let Some(span) = self.spans.get(at) else {
                    break None;
                };
                if span.depth.is_some() {
                    break span.depth;
                }
                match walked.get_mut(at) {
                    Some(walked) if !*walked => *walked = true,
                    _ => break None,
                }
                path.push(at);
                match span.caller {
                    Caller::Span(caller) => at = caller,
                    Caller::Unread => break Some(0),
                    Caller::Nobody => break None,
                }
            };
            for at in path.into_iter().rev() {
                depth = depth.map(|depth| depth.saturating_add(1));
                if let Some(span) = self.spans.get_mut(at) {
                    span.depth = depth;
                }
            }
        }
    }

    /// The request's time cut into stretches, each with the innermost span open then.
    fn stretches(&self) -> Vec<Stretch> {
        let mut turns: BTreeMap<u64, Vec<(usize, usize)>> = BTreeMap::new();
        for (at, span) in self.spans.iter().enumerate() {
            if let Some(depth) = span.depth
                && span.from < span.to
            {
                turns.entry(span.from).or_default().push((depth, at));
                turns.entry(span.to).or_default().push((depth, at));
            }
        }
        let mut open: BTreeSet<(usize, u64, usize)> = BTreeSet::new();
        let mut stretches: Vec<Stretch> = Vec::new();
        let mut before = 0;
        for (now, turning) in turns {
            if let Some((_, _, owner)) = open.last() {
                let elapsed = now.saturating_sub(before);
                match stretches.last_mut() {
                    Some(last) if last.owner == *owner => last.elapsed = last.elapsed.saturating_add(elapsed),
                    _ => stretches.push(Stretch { owner: *owner, elapsed }),
                }
            }
            before = now;
            for (depth, at) in turning {
                let from = self.spans.get(at).map_or(0, |span| span.from);
                let key = (depth, from, at);
                // The first turn of a span opens it, the second closes it
                if !open.remove(&key) {
                    open.insert(key);
                }
            }
        }
        stretches
    }

    /// The place of the process that `caller` called when `other` lies in or under a span of that process.
    fn called(&self, caller: usize, other: usize) -> Option<&'a Place> {
        let mut at = other;
        for _step in 0..STEPS_MAX {
            let span = self.spans.get(at)?;
            let above = match span.caller {
                Caller::Span(above) => above,
                Caller::Unread => 0,
                Caller::Nobody => return None,
            };
            if above == caller {
                let place = &self.spans.get(caller)?.line.place;
                return (span.line.place != *place).then_some(&span.line.place);
            }
            at = above;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use logweaver_core::Level;

    use super::*;
    use crate::fakes::{as_span, in_trace, line};

    fn span(name: &str, trace: u8, id: u8, parent: Option<u8>, elapsed: u64) -> Line {
        let line = line(0, "mailer", Level::Info, name);
        in_trace(as_span(line, id, Nanos::new(elapsed), parent), trace)
    }

    /// The names of the requests given, each with how many shares it has.
    fn told(given: &Given) -> Vec<(&str, usize)> {
        let slow = given.slow.iter();
        slow.map(|slow| (slow.line.message.as_str(), slow.shares.len()))
            .collect()
    }

    #[test]
    fn past_the_limit_the_shortest_request_loses_its_shares() {
        let requests = [span("long", 1, 1, None, 100), span("short", 2, 2, None, 50)];
        let mut kept = Kept::new(&requests, 3);
        for line in [
            span("short", 2, 2, None, 50),
            span("part of short", 2, 3, Some(2), 20),
            span("long", 1, 1, None, 100),
            span("part of long", 1, 4, Some(1), 60),
            span("another of short", 2, 5, Some(2), 10),
        ] {
            kept.offer(line);
        }
        let given = kept.given(10);
        assert_eq!(told(&given), [("long", 2), ("short", 0)]);
        assert_eq!(given.unshared, 1);
    }

    #[test]
    fn a_caller_is_found_past_the_limit() {
        let requests = [span("real", 1, 1, None, 100), span("called", 2, 2, Some(9), 50)];
        let mut kept = Kept::new(&requests, 1);
        for line in [
            span("real", 1, 1, None, 100),
            span("called", 2, 2, Some(9), 50),
            span("caller", 2, 9, None, 70),
        ] {
            kept.offer(line);
        }
        let given = kept.given(10);
        assert_eq!(told(&given), [("real", 1)]);
        assert_eq!((given.called, given.unshared), (0, 0));
    }

    #[test]
    fn spans_of_what_is_no_request_make_room() {
        let requests = [span("called", 1, 1, Some(9), 100), span("real", 2, 2, None, 50)];
        let mut kept = Kept::new(&requests, 2);
        for line in [
            span("called", 1, 1, Some(9), 100),
            span("caller", 1, 9, None, 100),
            span("real", 2, 2, None, 50),
            span("part", 2, 3, Some(2), 20),
        ] {
            kept.offer(line);
        }
        assert_eq!(told(&kept.given(10)), [("real", 2)]);
    }
}
