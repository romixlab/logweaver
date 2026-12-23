//! Since when a kind of failure occurs, how often, and whether steadily or in bursts.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;

use exact_units::{Count, Nanos, units};
use logweaver_answer::{
    About, Answer, Burst, Gap, History, Kind, Line, Pace, Place, Question, Since, SourceKind, Utc, Window,
};

use crate::ask::Desk;
use crate::journal::{SYSTEMD_TARGET, may_mix, mixed};
use crate::source::Begin;
use crate::why::{Errors, RUN_TARGET, errors};

/// Errors of a kind a pace is read from at least; fewer are [`Pace::Few`].
pub(crate) const PACE_MIN: usize = 4;

/// Kinds of line looked at for one answer.
pub(crate) const KINDS_MAX: usize = 1000;

/// Times of a kind of failure a pace is read from at most, the newest.
const TIMES_MAX: usize = 4096;

/// Bursts named at most: with more, those the shortest gaps part are given as one.
const BURSTS_MAX: usize = 64;

/// How many median gaps a gap is longer than to part two bursts.
const LONG_GAPS: u64 = 10;

/// A gap up to this parts no bursts, however short the median: a program that pauses is no new burst.
const LONG_MIN: Nanos<u64> = Nanos::new(1_000_000_000);

/// Fills the history of each kind of failure the window holds, over all files kept, the oldest beginning first.
///
/// `failed` are those kinds; what could not be read of the window is in the answer already.
///
/// A kind whose first error lies at the beginning of its log began then or earlier ([`logweaver_answer::Since`]).
pub(crate) fn history(desk: Desk<'_>, question: &Question, failed: &Errors, answer: &mut Answer) {
    let mut found = Kinds::only(failed.kinds.iter().cloned(), TIMES_MAX);
    found.name_cut("kinds of failure read", &mut answer.gaps);
    if found.tracks.is_empty() {
        return;
    }
    let about = about_all(&found);
    let whole = Window {
        from: Utc(0),
        to: Utc(i64::MAX),
    };
    let mut unsure = Vec::new();
    // One at a time: a gap of one source says nothing about the lines of another
    for (index, sources) in desk.sources.chunks(1).enumerate() {
        let one = Desk { sources, ..desk };
        let mut gaps = errors(one, question, whole, &about, &mut |line| found.add(index, line));
        // Every log begins later than the epoch: it is what `Since` tells
        gaps.retain(|gap| !matches!(gap, Gap::BeginsLater { .. }));
        if gaps.iter().any(hides_lines) {
            unsure.push(index);
        }
        answer.gaps.extend(gaps);
    }
    found.name_mixed(&mut answer.gaps);
    let begins: Vec<Vec<Begin>> = desk.sources.iter().map(|source| source.begins()).collect();
    let mut cut = 0_u64;
    let mut histories = Vec::new();
    for (kind, mut track) in found.tracks {
        // The window's scan found it, so an empty one was lost to a limit
        let Some(first) = track.first.take() else { continue };
        track.times.sort_unstable();
        cut = cut.max(track.count.get().saturating_sub(track.kept()));
        let pace = pace(&track.times);
        let begin = begins
            .get(first.source)
            .and_then(|begins| begin_of(begins, &first.place, &kind.unit));
        let known =
            begin.is_some_and(|begin| !unsure.contains(&first.source) && begins_before(begin, first.at, &track.times));
        histories.push(History {
            kind,
            place: Place {
                run: String::new(),
                ..first.place
            },
            since: if known {
                Since::Exactly(first.at)
            } else {
                Since::AtLeast(first.at)
            },
            last: track.last,
            count: track.count,
            pace,
        });
    }
    if cut > 0 {
        answer.gaps.push(Gap::Cut {
            what: "times of a failure read".to_owned(),
            given: Count::new(u64::try_from(TIMES_MAX).unwrap_or(u64::MAX)),
            of: Some(Count::new(
                cut.saturating_add(u64::try_from(TIMES_MAX).unwrap_or(u64::MAX)),
            )),
        });
    }
    // The kinds are in order already, and the sort keeps it for those that began at once
    histories.sort_by_key(|history| match history.since {
        Since::Exactly(at) | Since::AtLeast(at) => at,
        Since::Unknown(_) => Utc(i64::MIN),
    });
    answer.history.extend(histories);
}

/// What to ask for all lines of `kinds`: their units and targets.
fn about_all(kinds: &Kinds) -> About {
    let mut units: Vec<String> = kinds.tracks.keys().map(|kind| kind.unit.clone()).collect();
    units.dedup();
    // An empty name in the list would match no line
    if units.iter().any(String::is_empty) {
        units.clear();
    }
    let by_target = |kind: &Kind| !matches!(kind.target.as_str(), "" | SYSTEMD_TARGET | RUN_TARGET);
    let mut targets = Vec::new();
    // A killed run is told only to who asks for every target
    if kinds.tracks.keys().all(by_target) {
        targets.extend(kinds.tracks.keys().map(|kind| kind.target.clone()));
        targets.sort_unstable();
        targets.dedup();
    }
    About {
        units,
        targets,
        ..About::default()
    }
}

/// Whether `gap` says that lines of the past may be missing.
fn hides_lines(gap: &Gap) -> bool {
    matches!(
        gap,
        Gap::Lost { .. }
            | Gap::Cut { .. }
            | Gap::Unreadable { .. }
            | Gap::NoRight { .. }
            | Gap::HostSilent { .. }
            | Gap::Unknown(_)
    )
}

/// The beginning of the log that holds the lines of `unit` at `place`: the earliest of its unit, or of all units.
fn begin_of(begins: &[Begin], place: &Place, unit: &str) -> Option<Utc> {
    begins
        .iter()
        .filter(|begin| begin.place.source == place.source)
        .filter(|begin| begin.place.unit.is_empty() || begin.place.unit == unit)
        .map(|begin| begin.at)
        .min()
}

/// Whether a log that begins at `begin` shows that nothing came before `first`: it holds more time before it than
/// usually lies between two.
fn begins_before(begin: Utc, first: Utc, times: &[Utc]) -> bool {
    let before = apart(begin, first);
    match Rhythm::of(times) {
        Some(rhythm) => {
            let long = rhythm.long();
            // In bursts the usual gap is the longest quiet time between two
            let usual = if rhythm.longest() > long {
                rhythm.longest()
            } else {
                rhythm.usual().saturating_mul(2)
            };
            before > usual
        }
        None => before > 0,
    }
}

/// How `times`, in order, are spread: steady when most gaps are near the median, in bursts when a few long gaps part
/// groups of short ones.
pub fn pace(times: &[Utc]) -> Pace {
    if times.len() < PACE_MIN {
        return Pace::Few;
    }
    let Some(rhythm) = Rhythm::of(times) else {
        return Pace::Few;
    };
    let long = rhythm.long();
    if rhythm.longest() <= long && rhythm.usual() > 0 && rhythm.near() > rhythm.apart.len() / 2 {
        return Pace::Steady(Nanos::new(rhythm.usual()));
    }
    Pace::Bursts(bursts(times, long.max(rhythm.nth_longest(BURSTS_MAX))))
}

/// `times` in groups, parted where two are further apart than `long`.
fn bursts(times: &[Utc], long: u64) -> Vec<Burst> {
    times
        .chunk_by(|a, b| apart(*a, *b) <= long)
        .filter_map(|group| {
            Some(Burst {
                first: *group.first()?,
                last: *group.last()?,
                count: Count::new(u64::try_from(group.len()).unwrap_or(u64::MAX)),
            })
        })
        .collect()
}

/// The nanoseconds from `earlier` to `later`, 0 when they are the other way round.
pub(crate) fn apart(earlier: Utc, later: Utc) -> u64 {
    u64::try_from(later.0.saturating_sub(earlier.0)).unwrap_or(0)
}

/// The times between lines of a kind that follow each other.
pub(crate) struct Rhythm {
    /// In nanoseconds, the shortest first; never empty.
    apart: Vec<u64>,
}

impl Rhythm {
    /// The rhythm of `times`, in order; `None` for fewer than two.
    pub(crate) fn of(times: &[Utc]) -> Option<Self> {
        let mut gaps: Vec<u64> = times
            .iter()
            .zip(times.iter().skip(1))
            .map(|(a, b)| apart(*a, *b))
            .collect();
        gaps.sort_unstable();
        (!gaps.is_empty()).then_some(Self { apart: gaps })
    }

    /// The median; the shorter of the two in the middle.
    pub(crate) fn usual(&self) -> u64 {
        let middle = self.apart.len().saturating_sub(1) / 2;
        self.apart.get(middle).copied().unwrap_or(0)
    }

    /// How many are near the median: from half of it to twice as long.
    fn near(&self) -> usize {
        let usual = self.usual();
        let near = (usual / 2)..=usual.saturating_mul(2);
        self.apart.iter().filter(|gap| near.contains(*gap)).count()
    }

    /// Whether at least three in four are near the median, and it is no zero.
    pub(crate) fn is_regular(&self) -> bool {
        self.usual() > 0 && self.near().saturating_mul(4) >= self.apart.len().saturating_mul(3)
    }

    fn longest(&self) -> u64 {
        self.apart.last().copied().unwrap_or(0)
    }

    /// What one has to be longer than to part two bursts.
    fn long(&self) -> u64 {
        self.usual().saturating_mul(LONG_GAPS).max(LONG_MIN.get())
    }

    /// The `nth` longest; 0 when there are fewer.
    fn nth_longest(&self, nth: usize) -> u64 {
        let index = self.apart.len().checked_sub(nth);
        index.and_then(|index| self.apart.get(index)).copied().unwrap_or(0)
    }
}

/// The oldest line of a kind.
struct First {
    at: Utc,
    /// Its unit is the kind's, and empty here.
    place: Place,
    source: usize,
}

/// What is known of the lines of one kind.
pub(crate) struct Track {
    /// `None` before a line was seen.
    first: Option<First>,
    pub(crate) last: Utc,
    /// Where the last one is from: its place, with an empty unit as the kind has it, and which source gave it.
    pub(crate) place: Option<(Place, usize)>,
    count: Count<units::Line, u64>,
    /// How many times the run changed from one line to the next, the first included.
    runs: Count<units::Line, u64>,
    /// The run of the line added last.
    run: String,
    /// The first times the scans gave, up to the limit.
    pub(crate) times: Vec<Utc>,
}

impl Track {
    const fn new() -> Self {
        Self {
            first: None,
            last: Utc(i64::MIN),
            place: None,
            count: Count::new(0),
            runs: Count::new(0),
            run: String::new(),
            times: Vec::new(),
        }
    }

    /// Whether it came once a run: at least three in four of its lines are of another run than the one before.
    pub(crate) fn once_a_run(&self) -> bool {
        self.runs.get().saturating_mul(4) >= self.count.get().saturating_mul(3)
    }

    fn kept(&self) -> u64 {
        u64::try_from(self.times.len()).unwrap_or(u64::MAX)
    }

    fn add(&mut self, source: usize, at: Utc, place: Place, times_max: usize) {
        if self.count.get() == 0 || self.run != place.run {
            self.runs = self.runs.saturating_add(Count::new(1));
            self.run.clone_from(&place.run);
        }
        self.count = self.count.saturating_add(Count::new(1));
        if self.times.len() < times_max {
            self.times.push(at);
        }
        let oldest = self.first.as_ref().is_none_or(|first| at < first.at);
        let newest = self.place.is_none() || at > self.last;
        if newest {
            self.last = at;
            self.place = Some((place.clone(), source));
        }
        if oldest {
            self.first = Some(First { at, place, source });
        }
    }
}

/// Lines by kind, as scans give them.
pub(crate) struct Kinds {
    pub(crate) tracks: BTreeMap<Kind, Track>,
    /// Times kept of each kind.
    times_max: usize,
    /// No kind is taken that is not there.
    closed: bool,
    /// Lines of kinds beyond [`KINDS_MAX`] were dropped.
    cut: bool,
}

impl Kinds {
    /// None yet; each will keep `times_max` times.
    pub(crate) const fn new(times_max: usize) -> Self {
        Self {
            tracks: BTreeMap::new(),
            times_max,
            closed: false,
            cut: false,
        }
    }

    /// The first [`KINDS_MAX`] of `kinds`, without what is known of them; other kinds are not taken.
    fn only(kinds: impl IntoIterator<Item = Kind>, times_max: usize) -> Self {
        let mut kinds = kinds.into_iter();
        Self {
            tracks: kinds
                .by_ref()
                .take(KINDS_MAX)
                .map(|kind| (kind, Track::new()))
                .collect(),
            times_max,
            closed: true,
            cut: kinds.next().is_some(),
        }
    }

    /// Takes `line`, which source `source` gave.
    pub(crate) fn add(&mut self, source: usize, line: Line) {
        let Line {
            at,
            mut place,
            target,
            kind: text,
            ..
        } = line;
        let full = self.tracks.len() >= KINDS_MAX;
        let kind = Kind {
            unit: std::mem::take(&mut place.unit),
            target,
            text,
        };
        let track = match self.tracks.entry(kind) {
            Entry::Occupied(track) => track.into_mut(),
            Entry::Vacant(_) if self.closed => return,
            Entry::Vacant(_) if full => {
                self.cut = true;
                return;
            }
            Entry::Vacant(free) => free.insert(Track::new()),
        };
        track.add(source, at, place, self.times_max);
    }

    /// Says in `gaps` when lines were counted as one kind though their texts may differ.
    pub(crate) fn name_mixed(&self, gaps: &mut Vec<Gap>) {
        let of_journal = |track: &Track| {
            let place = track.place.as_ref();
            place.is_some_and(|(place, _)| place.source == SourceKind::Journal)
        };
        let is_mixed = |(kind, track): (&Kind, &Track)| {
            track.count.get() > 1 && of_journal(track) && may_mix(kind, SourceKind::Journal)
        };
        if self.tracks.iter().any(is_mixed) {
            gaps.push(mixed());
        }
    }

    /// Says in `gaps` that there were more kinds than are kept; `what` names them.
    pub(crate) fn name_cut(&self, what: &str, gaps: &mut Vec<Gap>) {
        if self.cut {
            gaps.push(Gap::Cut {
                what: what.to_owned(),
                given: Count::<units::Item, u64>::new(u64::try_from(KINDS_MAX).unwrap_or(u64::MAX)),
                of: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: i64 = 1_000_000_000;

    fn times(seconds: impl IntoIterator<Item = i64>) -> Vec<Utc> {
        seconds.into_iter().map(|s| Utc(s.saturating_mul(SECOND))).collect()
    }

    /// The bursts of `pace`; none for one that is not in bursts.
    fn bursts_of(pace: &Pace) -> &[Burst] {
        match pace {
            Pace::Bursts(bursts) => bursts,
            _ => &[],
        }
    }

    fn sizes(pace: &Pace) -> Vec<u64> {
        bursts_of(pace).iter().map(|burst| burst.count.get()).collect()
    }

    #[test]
    fn fewer_than_four_have_no_pace() {
        for n in 0..4 {
            assert_eq!(pace(&times(0..n)), Pace::Few, "{n}");
        }
        assert_eq!(pace(&times(0..4)), Pace::Steady(Nanos::new(1_000_000_000)));
    }

    #[test]
    fn gaps_near_the_median_are_steady() {
        assert_eq!(
            pace(&times([0, 58, 121, 180, 243])),
            Pace::Steady(Nanos::new(59_000_000_000))
        );
    }

    #[test]
    fn long_gaps_part_bursts() {
        let found = pace(&times([0, 1, 2, 500, 501, 502, 503, 2000]));
        assert_eq!(sizes(&found), [3, 4, 1]);
        let [_, second, _] = bursts_of(&found) else {
            assert_eq!(bursts_of(&found).len(), 3);
            return;
        };
        assert_eq!((second.first, second.last), (Utc(500 * SECOND), Utc(503 * SECOND)));
    }

    #[test]
    fn what_may_miss_lines_proves_no_beginning() {
        let place = Place {
            host: "north".to_owned(),
            unit: "mailer".to_owned(),
            source: SourceKind::Run,
            run: String::new(),
        };
        assert!(hides_lines(&Gap::Lost {
            place: place.clone(),
            by: logweaver_answer::LostBy::Buffer,
            count: Count::new(3),
        }));
        assert!(!hides_lines(&Gap::BeginsLater { place, at: Utc(5) }));
    }

    #[test]
    fn kinds_past_the_limit_are_cut_and_named() {
        let kind = |n: usize| Kind {
            unit: "mailer".to_owned(),
            target: "mailer".to_owned(),
            text: format!("failure {n}"),
        };
        let named = |count: usize| {
            let kinds = Kinds::only((0..count).map(kind), 1);
            let mut gaps = Vec::new();
            kinds.name_cut("kinds of failure read", &mut gaps);
            (kinds.tracks.len(), gaps.len())
        };
        assert_eq!(named(KINDS_MAX), (KINDS_MAX, 0));
        assert_eq!(named(KINDS_MAX.saturating_add(1)), (KINDS_MAX, 1));
    }

    #[test]
    fn errors_of_one_moment_are_one_burst() {
        assert_eq!(sizes(&pace(&[Utc(5); 9])), [9]);
    }

    #[test]
    fn a_short_pause_parts_nothing() {
        let quick: Vec<Utc> = (0..10)
            .map(|n| Utc(n * 1_000_000 + if n > 5 { 40_000_000 } else { 0 }))
            .collect();
        assert_eq!(pace(&quick), Pace::Steady(Nanos::new(1_000_000)));
    }

    #[test]
    fn gaps_of_every_length_are_one_burst() {
        assert_eq!(sizes(&pace(&times([0, 1, 2, 7, 22, 52]))), [6]);
    }

    #[test]
    fn many_bursts_are_joined_and_none_is_lost() {
        let many = times((0..200).flat_map(|n| (0..3).map(move |i| n * 1000 + n * n + i)));
        let found = sizes(&pace(&many));
        assert_eq!(found.len(), BURSTS_MAX);
        assert_eq!(found.iter().sum::<u64>(), 600);
    }

    #[test]
    fn times_at_the_ends_of_the_range_are_no_overflow() {
        let far = [Utc(i64::MIN), Utc(-1), Utc(0), Utc(1), Utc(i64::MAX)];
        assert_eq!(sizes(&pace(&far)).iter().sum::<u64>(), 5);
    }

    #[test]
    fn a_first_error_within_the_usual_gap_of_the_logs_beginning_may_be_older() {
        let steady = times([100, 160, 220, 280]);
        assert!(!begins_before(Utc(100 * SECOND), Utc(100 * SECOND), &steady));
        assert!(!begins_before(Utc(20 * SECOND), Utc(100 * SECOND), &steady));
        assert!(begins_before(Utc(-30 * SECOND), Utc(100 * SECOND), &steady));
        let one = times([100]);
        assert!(!begins_before(Utc(100 * SECOND), Utc(100 * SECOND), &one));
        assert!(begins_before(Utc(99 * SECOND), Utc(100 * SECOND), &one));
    }
}
