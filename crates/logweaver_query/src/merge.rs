//! Answers of several PCs to one question, put together.

use std::cmp::{Ordering, Reverse};
use std::collections::BTreeMap;

use exact_units::{Count, Nanos};
use logweaver_answer::{
    Answer, Beside, Cause, Change, Failure, FieldIs, Gap, History, Line, Link, Linked, Order, Question, Quiet, RunInfo,
    Share, Sight, Since, Slow, Utc, Wanted,
};

use crate::beside::NEAR;
use crate::rounds::SHARED_FIELDS;
use crate::why::{self, Spans};

/// What a PC gave to a question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Its answer.
    Answer(Box<Answer>),
    /// It did not answer.
    Silent {
        /// Its name.
        host: String,
        /// Why.
        why: String,
    },
}

/// One answer to `question` from the replies of several PCs: each list in its own order over all of them, cut to the
/// question's limits, and a gap for each PC that was silent.
///
/// Failures of one trace on two PCs join: a failure takes the lines and, when it names none itself, the cause that
/// another PC's answer holds for its trace. A line is no cause unless it is before the failure whatever the errors of
/// both clocks, nor when it names another turn, session or request.
///
/// The replies of a second round ([`crate::rounds`]) go into the same list. Their lines are linked to the failures by
/// trace, else by a field of [`SHARED_FIELDS`]; a question for failures gets no lines beside them.
///
/// A request that another PC's listed request called is a part of that one: the caller takes its shares, and it is not
/// listed. One called from a span inside a request stays listed, since the answers do not hold that span.
///
/// Times are UTC of each PC; one whose clock error is larger than the time between two lines is named by
/// [`logweaver_answer::Gap::Clock`]. The sight is the narrowest of the answers.
pub fn merge(question: &Question, replies: Vec<Reply>) -> Answer {
    let mut answers = Vec::new();
    let mut gaps = Vec::new();
    for reply in replies {
        match reply {
            Reply::Answer(answer) => answers.push(*answer),
            Reply::Silent { host, why } => gaps.push(Gap::HostSilent { host, why }),
        }
    }
    let mut merged = Answer {
        hosts: hosts(&answers),
        ..Answer::empty("", question.window, narrowest(&answers))
    };
    let mut cuts = Cuts::new(question);
    let mut clocks = Clocks::default();
    for gap in answers.iter_mut().flat_map(|a| a.gaps.drain(..)) {
        match gap {
            Gap::Cut { what, given, of } => cuts.said(what, given.get(), of.map(Count::get)),
            Gap::Clock { host, error } => clocks.name(&host, error),
            gap => gaps.push(gap),
        }
    }
    let failures = join(&answers, &mut cuts);
    if !matches!(question.wanted, Wanted::Lines { .. }) {
        // They were asked for to be linked
        for answer in &mut answers {
            answer.lines.clear();
        }
    }
    lists(question, answers, failures, &mut cuts, &mut merged);
    clocks.compare(merged.lines.iter());
    clocks.compare(merged.failures.iter().flat_map(lines_of));
    clocks.compare(merged.changes.iter().map(|change| &change.line));
    for gap in gaps.into_iter().chain(clocks.gaps()).chain(cuts.gaps()) {
        if !merged.gaps.contains(&gap) {
            merged.gaps.push(gap);
        }
    }
    merged
}

/// The names of the PCs that answered, each once.
fn hosts(answers: &[Answer]) -> Vec<String> {
    let mut hosts: Vec<String> = answers.iter().flat_map(|a| a.hosts.iter().cloned()).collect();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// The sight all of `answers` had. Without an answer nothing was seen, so it is the narrowest there is.
fn narrowest(answers: &[Answer]) -> Sight {
    if !answers.is_empty() && answers.iter().all(|a| a.sight == Sight::Private) {
        Sight::Private
    } else {
        Sight::Plain
    }
}

/// Fills the lists of `merged` from `answers`, each in its order and cut; `failures` are the answers' failures, joined.
fn lists(question: &Question, answers: Vec<Answer>, failures: Vec<Vec<Failure>>, cuts: &mut Cuts, merged: &mut Answer) {
    let far = |failure: &Failure| question.at.map(|at| failure.line.at.0.abs_diff(at.0));
    merged.failures = cuts.list(
        "failures",
        failures,
        |a, b| a.line == b.line,
        |a, b| far(a).cmp(&far(b)).then(b.line.at.cmp(&a.line.at)),
    );
    let mut parts = Parts::default();
    for answer in answers {
        parts.lines.push(answer.lines);
        parts.runs.push(answer.runs);
        parts.changes.push(answer.changes);
        parts.beside.push(answer.beside);
        parts.history.push(answer.history);
        parts.quiet.push(answer.quiet);
        parts.slow.push(answer.slow);
    }
    if let Some(first) = merged.failures.first() {
        // Each PC looked around its own first failure; what is far from the first of all is not beside it
        let near = |at: Utc| at.0.abs_diff(first.line.at.0) <= NEAR.get().unsigned_abs();
        for part in &mut parts.beside {
            part.retain(|beside| near(beside.first));
        }
    }
    let newest = matches!(
        question.wanted,
        Wanted::Lines {
            order: Order::Newest,
            ..
        }
    );
    merged.lines = cuts.list("lines", parts.lines, PartialEq::eq, |a, b| {
        if newest { b.at.cmp(&a.at) } else { a.at.cmp(&b.at) }
    });
    merged.runs = cuts.list(
        "runs",
        parts.runs,
        |a, b| a.place == b.place,
        |a, b| a.started.cmp(&b.started),
    );
    merged.changes = cuts.list(
        "changes",
        parts.changes,
        |a, b| a.line == b.line,
        |a, b| b.line.at.cmp(&a.line.at),
    );
    merged.beside = cuts.list("other failures", parts.beside, PartialEq::eq, |a, b| {
        a.first.cmp(&b.first)
    });
    merged.history = cuts.list("histories", parts.history, PartialEq::eq, |a, b| {
        since(a.since).cmp(&since(b.since))
    });
    merged.quiet = cuts.list("silent lines", parts.quiet, PartialEq::eq, |a, b| a.last.cmp(&b.last));
    merged.slow = cuts.list(
        "slow requests",
        vec![continued(once_each(parts.slow, |a, b| a.line == b.line))],
        |_, _| false,
        |a, b| b.line.elapsed.cmp(&a.line.elapsed),
    );
}

/// The lists of several answers, one part per PC.
#[derive(Default)]
struct Parts {
    lines: Vec<Vec<Line>>,
    runs: Vec<Vec<RunInfo>>,
    changes: Vec<Vec<Change>>,
    beside: Vec<Vec<Beside>>,
    history: Vec<Vec<History>>,
    quiet: Vec<Vec<Quiet>>,
    slow: Vec<Vec<Slow>>,
}

/// `requests` without those another PC's request among them called, whose shares go to the caller.
///
/// They are found by the caller's span in the same trace. The deepest goes first, so a request carried on over three
/// PCs ends as one. Requests that call each other in a circle stay.
fn continued(requests: Vec<Slow>) -> Vec<Slow> {
    let mut by_span = BTreeMap::new();
    for (at, request) in requests.iter().enumerate() {
        if let (Some(trace), Some(span)) = (request.line.trace, request.line.span) {
            by_span.entry((trace.0, span.0)).or_insert(at);
        }
    }
    let caller_of = |request: &Slow| {
        let (trace, parent) = (request.line.trace?, request.line.parent?);
        let at = *by_span.get(&(trace.0, parent.0))?;
        let caller = requests.get(at)?;
        (caller.line.place.host != request.line.place.host).then_some(at)
    };
    let callers: Vec<Option<usize>> = requests.iter().map(caller_of).collect();
    // How many requests each still waits for
    let mut waits = vec![0_usize; requests.len()];
    for caller in callers.iter().flatten() {
        if let Some(waits) = waits.get_mut(*caller) {
            *waits = waits.saturating_add(1);
        }
    }
    let whole = waits.iter().enumerate().filter(|(_, waits)| **waits == 0);
    let mut whole: Vec<usize> = whole.map(|(at, _)| at).collect();
    let mut held: Vec<Option<Slow>> = requests.into_iter().map(Some).collect();
    while let Some(at) = whole.pop() {
        let Some(caller) = callers.get(at).copied().flatten() else {
            continue;
        };
        let part = held.get_mut(at).and_then(Option::take);
        if let (Some(part), Some(Some(request))) = (part, held.get_mut(caller)) {
            take_over(request, part.shares);
        }
        if let Some(waits) = waits.get_mut(caller) {
            *waits = waits.saturating_sub(1);
            if *waits == 0 {
                whole.push(caller);
            }
        }
    }
    held.into_iter().flatten().collect()
}

/// Gives the time `caller` spent in its own span to `shares`, those of a request it called.
///
/// They get no more than that time, the largest first, so all shares still add up to the request's time. What is left
/// stays the caller's own: how much of it was the way to the other PC is not known.
fn take_over(caller: &mut Slow, shares: Vec<Share>) {
    let kind = Some(caller.line.kind());
    let is_own = |share: &&mut Share| share.kind == kind && share.place == caller.line.place;
    let Some(own) = caller.shares.iter_mut().find(is_own) else {
        return;
    };
    let mut left = own.elapsed.get();
    let mut moved = Vec::new();
    for mut share in shares {
        let elapsed = share.elapsed.get().min(left);
        left = left.saturating_sub(elapsed);
        share.elapsed = Nanos::new(elapsed);
        moved.push(share);
    }
    own.elapsed = Nanos::new(left);
    for share in moved {
        let same = |held: &&mut Share| held.kind == share.kind && held.place == share.place;
        if let Some(held) = caller.shares.iter_mut().find(same) {
            held.elapsed = Nanos::new(held.elapsed.get().saturating_add(share.elapsed.get()));
        } else {
            caller.shares.push(share);
        }
    }
    caller.shares.retain(|share| share.elapsed.get() > 0);
    caller.shares.sort_by_key(|share| Reverse(share.elapsed.get()));
}

/// The time a kind of failure is known to begin at. One of an unknown sort comes last.
fn since(since: Since) -> Utc {
    match since {
        Since::Exactly(at) | Since::AtLeast(at) => at,
        Since::Unknown(_) => Utc(i64::MAX),
    }
}

/// The failures of each answer, each with what the other answers hold for its trace.
fn join(answers: &[Answer], cuts: &mut Cuts) -> Vec<Vec<Failure>> {
    let of_answer = |(at, answer): (usize, &Answer)| {
        let failures = answer.failures.iter().map(|failure| {
            let others = answers.iter().enumerate().filter(|(other, _)| *other != at);
            let others: Vec<&Answer> = others.map(|(_, answer)| answer).collect();
            joined(failure, &others, cuts)
        });
        failures.collect()
    };
    answers.iter().enumerate().map(of_answer).collect()
}

/// `failure` with the lines of its trace, turn or session that `others` hold, and a cause from them when it has none.
///
/// A line it holds already is not added again, also when it stands among the repeats of another.
/// What its own PC refused as the cause stays refused: only what the others add is judged, by the same rule
/// ([`Spans::may_cause`]). The cause is told before the lines are cut, so no cut hides it.
fn joined(failure: &Failure, others: &[&Answer], cuts: &mut Cuts) -> Failure {
    let mut joined = failure.clone();
    let theirs = || others.iter().flat_map(|other| &other.failures);
    let known = theirs()
        .flat_map(lines_of)
        .chain(others.iter().flat_map(|other| &other.lines));
    let named = Spans::of(lines_of(failure)).joins(&failure.line).0;
    let linked: Vec<Linked> = known
        .filter_map(|line| {
            let by = link(line, failure, &named)?;
            Some(Linked { line: line.clone(), by })
        })
        .collect();
    // The lines around a line may name its turn, so all that are known are looked at
    let spans = Spans::of(lines_of(failure).chain(linked.iter().map(|linked| &linked.line)));
    let by_trace = |line: &Line| Linked {
        line: line.clone(),
        by: Link::Trace,
    };

    let mut held: Option<&Failure> = None;
    for other in theirs().filter(|other| is_known(&other.cause)) {
        let may_cause = other.line == failure.line
            || (in_trace_of(&other.line, failure) && spans.may_cause(&by_trace(&other.line), &failure.line));
        if may_cause && held.is_none_or(|held| other.line.at < held.line.at) {
            held = Some(other);
        }
    }
    // The same failure on another PC: its lines were judged there, as those of this one were
    for same in theirs().filter(|other| other.line == failure.line) {
        for linked in &same.related {
            relate(&mut joined, linked.clone());
        }
    }
    let judged = joined.related.len();
    for linked in linked {
        relate(&mut joined, linked);
    }
    if !is_known(&joined.cause) {
        let added = joined.related.iter().skip(judged);
        let earliest = added
            .filter(|linked| spans.may_cause(linked, &failure.line))
            .min_by_key(|linked| linked.line.at);
        let earliest = earliest.map(|linked| Cause::Earlier(linked.clone()));
        if let Some(cause) = held.map(|held| held.cause.clone()).or(earliest) {
            joined.cause = cause;
        }
    }
    if let Some(Gap::Cut { what, given, of }) = why::keep_best(&mut joined.related, false, failure.line.at) {
        cuts.said(what, given.get(), of.map(Count::get));
    }
    joined
}

/// What links `line` of another answer to `failure`, whose join fields are `named`.
fn link(line: &Line, failure: &Failure, named: &[FieldIs]) -> Option<Link> {
    if in_trace_of(line, failure) {
        return Some(Link::Trace);
    }
    let shared = |join: &&FieldIs| {
        SHARED_FIELDS.contains(&join.name.as_str()) && line.field(&join.name) == Some(join.value.as_str())
    };
    named.iter().find(shared).map(|join| Link::Field(join.name.clone()))
}

/// Whether `line` belongs to the trace of `failure`.
fn in_trace_of(line: &Line, failure: &Failure) -> bool {
    line.trace.is_some() && line.trace == failure.line.trace
}

/// Whether a cause says what it is.
const fn is_known(cause: &Cause) -> bool {
    matches!(cause, Cause::Named(_) | Cause::Earlier(_))
}

/// Adds `linked` to the lines of `failure` unless it holds the line already.
fn relate(failure: &mut Failure, linked: Linked) {
    let held = lines_of(failure).any(|line| holds(line, &linked.line));
    if !held {
        failure.related.push(linked);
    }
}

/// Whether `other` is `line` or one of its repeats.
fn holds(line: &Line, other: &Line) -> bool {
    let last = line.repeats.as_ref().map_or(line.at, |repeats| repeats.last);
    line == other
        || (line.place == other.place && line.kind() == other.kind() && line.at <= other.at && other.at <= last)
}

/// The lines of `failure`: its own, that of its cause and those linked to it.
pub(crate) fn lines_of(failure: &Failure) -> impl Iterator<Item = &Line> {
    let cause = match &failure.cause {
        Cause::Earlier(linked) => Some(&linked.line),
        _ => None,
    };
    let related = failure.related.iter().map(|linked| &linked.line);
    [&failure.line].into_iter().chain(cause).chain(related)
}

/// The names of the lists that [`Limits::given_max`](logweaver_answer::Limits) cuts, as [`Gap::Cut`] tells them.
pub const LISTS: [&str; 9] = [
    "lines",
    "failures",
    "runs",
    "changes",
    "other failures",
    "histories",
    "silent lines",
    "slow requests",
    "lanes",
];

/// What limits cut: in the PCs' answers and in the merged one.
struct Cuts {
    /// Items of a list at most.
    max: usize,
    /// By what was cut: how many were given and how many there are, over all PCs; `None` when one did not count.
    said: BTreeMap<String, (u64, Option<u64>)>,
}

impl Cuts {
    fn new(question: &Question) -> Self {
        Self {
            max: usize::try_from(question.limits.given_max.get()).unwrap_or(usize::MAX),
            said: BTreeMap::new(),
        }
    }

    /// Adds a cut an answer names to those of the same name.
    fn said(&mut self, what: String, given: u64, of: Option<u64>) {
        let sum = self.said.entry(what).or_insert((0, Some(0)));
        sum.0 = sum.0.saturating_add(given);
        sum.1 = sum.1.zip(of).map(|(a, b)| a.saturating_add(b));
    }

    /// One list of `parts`, one per PC: without what an earlier part holds too, told by `same`, in `order`, cut to the
    /// limit. A cut of the list `what`, here or by a PC, is named once for the whole list.
    fn list<T>(
        &mut self,
        what: &str,
        parts: Vec<Vec<T>>,
        same: impl Fn(&T, &T) -> bool,
        order: impl Fn(&T, &T) -> Ordering,
    ) -> Vec<T> {
        let mut all = once_each(parts, same);
        all.sort_by(order);
        let held = items(all.len());
        all.truncate(self.max);
        let given = items(all.len());
        let said = self.said.remove(what);
        if said.is_some() || given < held {
            let missing = said.map_or(Some(0), |(given, of)| of.map(|of| of.saturating_sub(given)));
            let of = missing.map(|missing| held.saturating_add(missing));
            self.said.insert(what.to_owned(), (given, of));
        }
        all
    }

    /// The gaps that name the cuts: those of the reading first, then those of the lists.
    fn gaps(self) -> impl Iterator<Item = Gap> {
        let (lists, rest): (Vec<_>, Vec<_>) = self
            .said
            .into_iter()
            .partition(|(what, _)| LISTS.contains(&what.as_str()));
        rest.into_iter().chain(lists).map(|(what, (given, of))| Gap::Cut {
            what,
            given: Count::new(given),
            of: of.map(Count::new),
        })
    }
}

/// The items of `parts`, one part per PC, without what an earlier part holds too, told by `same`.
fn once_each<T>(parts: Vec<Vec<T>>, same: impl Fn(&T, &T) -> bool) -> Vec<T> {
    let mut all: Vec<T> = Vec::new();
    for part in parts {
        // Only parts before are looked at: one PC may have logged the same line twice
        let fresh: Vec<T> = part
            .into_iter()
            .filter(|item| !all.iter().any(|held| same(held, item)))
            .collect();
        all.extend(fresh);
    }
    all
}

/// `len` as a count of items.
fn items(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// The PCs whose clocks may put lines in a wrong order, each with its largest error; `None` when one is unknown.
#[derive(Default)]
struct Clocks(BTreeMap<String, Option<Nanos<u64>>>);

impl Clocks {
    /// Names the clock of `host` as off by up to `error`.
    fn name(&mut self, host: &str, error: Option<Nanos<u64>>) {
        let known = self.0.get(host).copied().unwrap_or(error);
        let worst = known.zip(error).map(|(a, b)| a.max(b));
        self.0.insert(host.to_owned(), worst);
    }

    /// Names each PC with a line whose error is larger than the time to the nearest line of another PC: which of the
    /// two came first is not known.
    fn compare<'a>(&mut self, lines: impl Iterator<Item = &'a Line>) {
        let mut lines: Vec<&Line> = lines.collect();
        lines.sort_by_key(|line| line.at);
        self.pass(lines.iter().copied());
        self.pass(lines.iter().rev().copied());
    }

    /// Compares each line with the nearest one of another PC before it in `lines`.
    fn pass<'a>(&mut self, lines: impl Iterator<Item = &'a Line>) {
        // The last line, and the last one of another PC than that
        let mut last: Option<&Line> = None;
        let mut other: Option<&Line> = None;
        for line in lines {
            if last.is_some_and(|l| l.place.host != line.place.host) {
                other = last;
            }
            if let Some(other) = other {
                let apart = line.at.0.abs_diff(other.at.0);
                if line.error.is_none_or(|error| error.get() > apart) {
                    self.name(&line.place.host, line.error);
                }
            }
            last = Some(line);
        }
    }

    fn gaps(self) -> impl Iterator<Item = Gap> {
        self.0.into_iter().map(|(host, error)| Gap::Clock { host, error })
    }
}

#[cfg(test)]
mod tests {
    use logweaver_core::Level;

    use super::*;
    use crate::fakes::line;

    fn on(host: &str, at: i64, error: Option<u64>) -> Line {
        let mut line = line(at, "mailer", Level::Info, "sent");
        line.place.host = host.to_owned();
        line.error = error.map(Nanos::new);
        line
    }

    fn named(lines: &[Line]) -> Vec<Gap> {
        let mut clocks = Clocks::default();
        clocks.compare(lines.iter());
        clocks.gaps().collect()
    }

    fn clock(host: &str, error: Option<u64>) -> Gap {
        Gap::Clock {
            host: host.to_owned(),
            error: error.map(Nanos::new),
        }
    }

    #[test]
    fn a_clock_is_named_when_its_error_is_larger_than_the_time_between_two_pcs_lines() {
        let lines = [on("north", 100, Some(51)), on("south", 150, Some(50))];
        assert_eq!(
            named(&lines),
            [clock("north", Some(51))],
            "an error as large as the time is none"
        );
    }

    #[test]
    fn lines_of_one_pc_are_in_order_whatever_its_error() {
        let lines = [on("north", 100, None), on("north", 101, Some(1000))];
        assert_eq!(named(&lines), []);
    }

    #[test]
    fn an_unknown_error_outweighs_a_known_one() {
        let lines = [
            on("north", 100, Some(90)),
            on("south", 150, Some(0)),
            on("north", 160, None),
        ];
        assert_eq!(named(&lines), [clock("north", None)]);
    }

    #[test]
    fn a_line_is_compared_past_the_lines_of_its_own_pc() {
        let lines = [
            on("south", 0, Some(0)),
            on("north", 10, Some(5)),
            on("north", 20, Some(21)),
        ];
        assert_eq!(named(&lines), [clock("north", Some(21))]);
    }

    #[test]
    fn cuts_of_the_reading_add_up_over_the_pcs() {
        let mut cuts = Cuts {
            max: 1,
            said: BTreeMap::new(),
        };
        cuts.said("records read".to_owned(), 5, Some(9));
        cuts.said("records read".to_owned(), 7, Some(8));
        cuts.said("related lines".to_owned(), 1, Some(2));
        cuts.said("related lines".to_owned(), 1, None);
        assert_eq!(cuts.said.get("records read"), Some(&(12, Some(17))));
        assert_eq!(cuts.said.get("related lines"), Some(&(2, None)), "one did not count");
    }
}
