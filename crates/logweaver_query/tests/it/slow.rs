//! Slow requests and where their time went.

use std::cell::Cell;

use exact_units::{Count, Nanos};
use logweaver_answer::{About, Answer, Gap, Limits, Line, LostBy, Question, Share, Sight, Utc, Wanted, Window};
use logweaver_core::{Level, SpanId, TraceId};
use logweaver_query::ask::{Desk, ask};
use logweaver_query::fakes::{FakeSource, as_span, in_trace, line};
use logweaver_query::slow::shares;
use logweaver_query::source::{Begin, Each, Scan, Source};

/// A span of `unit` in trace 1, open from `from` to `to`.
fn span(unit: &str, name: &str, id: u8, parent: Option<u8>, from: i64, to: i64) -> Line {
    let elapsed = Nanos::new(u64::try_from(to.checked_sub(from).unwrap()).unwrap());
    in_trace(as_span(line(from, unit, Level::Info, name), id, elapsed, parent), 1)
}

/// The shares as unit, name and length; the name is `-` for the way to the unit.
fn told(shares: &[Share]) -> Vec<(&str, &str, u64)> {
    shares
        .iter()
        .map(|share| {
            let name = share.kind.as_ref().map_or("-", |kind| kind.text.as_str());
            (share.place.unit.as_str(), name, share.elapsed.get())
        })
        .collect()
}

/// The shares of `request`, checked to add up to its time.
fn shared(request: &Line, spans: &[Line]) -> Vec<Share> {
    let shares = shares(request, spans);
    let sum: u64 = shares.iter().map(|share| share.elapsed.get()).sum();
    assert_eq!(sum, request.elapsed.unwrap().get(), "the shares add up");
    shares
}

#[test]
fn a_request_alone_has_all_its_time() {
    let request = span("mailer", "send", 1, None, 100, 200);
    assert_eq!(told(&shared(&request, &[])), [("mailer", "send", 100)]);
    let itself = [request.clone()];
    assert_eq!(told(&shared(&request, &itself)), [("mailer", "send", 100)]);
}

#[test]
fn a_request_without_a_length_has_no_shares() {
    assert_eq!(shares(&line(100, "mailer", Level::Info, "send"), &[]), []);
    assert_eq!(shared(&span("mailer", "send", 1, None, 100, 100), &[]), []);
}

#[test]
fn each_moment_goes_to_the_innermost_span() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let spans = [
        span("mailer", "render", 2, Some(1), 10, 70),
        span("mailer", "read", 3, Some(2), 20, 60),
        span("mailer", "read", 4, Some(1), 80, 90),
    ];
    let expected = [("mailer", "read", 50), ("mailer", "send", 30), ("mailer", "render", 20)];
    assert_eq!(told(&shared(&request, &spans)), expected);
    let mut turned = spans.to_vec();
    turned.reverse();
    assert_eq!(told(&shared(&request, &turned)), expected, "in any order");
}

#[test]
fn spans_side_by_side_do_not_count_twice() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let spans = [
        span("mailer", "left", 2, Some(1), 0, 60),
        span("mailer", "right", 3, Some(1), 40, 100),
    ];
    let expected = [("mailer", "right", 60), ("mailer", "left", 40)];
    assert_eq!(told(&shared(&request, &spans)), expected);
}

#[test]
fn the_time_around_a_called_process_is_the_way_to_it() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let spans = [
        span("mailer", "call", 2, Some(1), 10, 90),
        span("store", "read", 3, Some(2), 25, 75),
    ];
    let expected = [("store", "read", 50), ("store", "-", 30), ("mailer", "send", 20)];
    assert_eq!(told(&shared(&request, &spans)), expected);
}

#[test]
fn own_work_that_touches_no_call_stays_the_callers() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let spans = [
        span("mailer", "render", 2, Some(1), 30, 50),
        span("store", "read", 3, Some(1), 60, 90),
    ];
    let expected = [
        ("mailer", "send", 30),
        ("store", "read", 30),
        ("mailer", "render", 20),
        ("store", "-", 20),
    ];
    let shares = shared(&request, &spans);
    let mut parts = told(&shares);
    parts.sort_by_key(|(unit, name, ns)| (std::cmp::Reverse(*ns), *unit, *name == "-"));
    assert_eq!(parts, expected);
}

#[test]
fn clocks_that_differ_and_children_that_outlast_add_nothing() {
    let request = span("mailer", "send", 1, None, 100, 200);
    let early = [span("store", "read", 2, Some(1), 90, 150)];
    assert_eq!(
        told(&shared(&request, &early)),
        [("store", "-", 50), ("store", "read", 50)]
    );
    let late = [
        span("mailer", "call", 2, Some(1), 120, 140),
        span("mailer", "flush", 3, Some(2), 130, 900),
    ];
    let expected = [("mailer", "flush", 70), ("mailer", "send", 20), ("mailer", "call", 10)];
    assert_eq!(told(&shared(&request, &late)), expected);
    let outside = [span("store", "read", 2, Some(1), 300, 400)];
    assert_eq!(told(&shared(&request, &outside)), [("mailer", "send", 100)]);
}

#[test]
fn a_damaged_tree_still_adds_up() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let circle = [
        span("mailer", "a", 2, Some(3), 0, 50),
        span("mailer", "b", 3, Some(2), 0, 50),
        span("mailer", "c", 4, Some(4), 0, 50),
    ];
    assert_eq!(told(&shared(&request, &circle)), [("mailer", "send", 100)]);
    let twice = [
        span("mailer", "read", 2, Some(1), 0, 50),
        span("mailer", "read", 2, Some(1), 0, 50),
    ];
    assert_eq!(
        told(&shared(&request, &twice)),
        [("mailer", "read", 50), ("mailer", "send", 50)]
    );
    let mut far = span("mailer", "send", 1, None, 0, 100);
    far.at = Utc(i64::MAX);
    assert_eq!(told(&shared(&far, &twice)), [("mailer", "send", 100)]);
}

#[test]
fn a_span_whose_parent_was_not_read_counts_and_another_request_does_not() {
    let request = span("mailer", "send", 1, None, 0, 100);
    let spans = [
        span("mailer", "read", 2, Some(9), 0, 40),
        span("mailer", "other", 3, None, 50, 90),
    ];
    let expected = [("mailer", "send", 60), ("mailer", "read", 40)];
    assert_eq!(told(&shared(&request, &spans)), expected);

    let untraced = |mut line: Line| {
        line.trace = None;
        line
    };
    let spans = spans.map(untraced);
    let request = untraced(request);
    assert_eq!(told(&shared(&request, &spans)), [("mailer", "send", 100)], "no trace");
}

fn answer(lines: Vec<Line>, units: &[&str], given_max: u32) -> Answer {
    answer_of(&FakeSource::new(lines), units, given_max)
}

fn answer_of(source: &dyn Source, units: &[&str], given_max: u32) -> Answer {
    let sources = [source];
    let desk = Desk {
        host: "north",
        sources: &sources,
        sight: Sight::Plain,
        now: Utc(1_000),
    };
    let question = Question {
        window: Window {
            from: Utc(0),
            to: Utc(1_000),
        },
        at: None,
        about: About {
            units: units.iter().map(|unit| (*unit).to_owned()).collect(),
            ..About::default()
        },
        wanted: Wanted::Slow,
        limits: Limits {
            given_max: Count::new(given_max),
            ..Limits::default()
        },
    };
    ask(desk, &question)
}

fn names(answer: &Answer) -> Vec<&str> {
    answer.slow.iter().map(|slow| slow.line.message.as_str()).collect()
}

#[test]
fn the_longest_requests_come_first_and_the_earlier_of_two_alike() {
    let lines = vec![
        span("mailer", "short", 1, None, 0, 10),
        span("mailer", "late", 2, None, 500, 600),
        span("mailer", "early", 3, None, 100, 200),
        span("mailer", "child", 4, Some(3), 100, 190),
        line(300, "mailer", Level::Error, "an instant"),
    ];
    let answer = answer(lines, &[], 200);
    assert_eq!(names(&answer), ["early", "late", "short"]);
    assert_eq!(answer.gaps, []);
}

#[test]
fn a_limit_names_how_many_requests_there_are() {
    let lines = (1..=5_u8)
        .map(|id| span("mailer", "send", id, None, 0, i64::from(id) * 10))
        .collect();
    let answer = answer(lines, &[], 2);
    let lengths: Vec<u64> = answer.slow.iter().map(|s| s.line.elapsed.unwrap().get()).collect();
    assert_eq!(lengths, [50, 40]);
    let cut = Gap::Cut {
        what: "slow requests".to_owned(),
        given: Count::new(2),
        of: Some(Count::new(5)),
    };
    assert_eq!(answer.gaps, [cut]);
}

#[test]
fn shares_reach_into_programs_that_were_not_asked_about() {
    let lines = vec![
        span("mailer", "send", 1, None, 0, 100),
        span("store", "read", 2, Some(1), 20, 80),
    ];
    let of_mailer = answer(lines.clone(), &["mailer"], 200);
    let slow = of_mailer.slow.first().unwrap();
    assert_eq!(told(&slow.shares), [("store", "read", 60), ("store", "-", 40)]);
    // The caller of the store's span is in the logs, so that span is no request
    assert_eq!(answer(lines, &["store"], 200).slow, []);
}

#[test]
fn a_span_whose_parent_is_in_no_log_is_a_request() {
    let lines = vec![span("store", "read", 2, Some(1), 20, 80)];
    assert_eq!(names(&answer(lines, &[], 200)), ["read"]);
}

#[test]
fn nothing_logged_gives_nothing() {
    let answer = answer(Vec::new(), &[], 200);
    assert!(answer.slow.is_empty() && answer.gaps.is_empty());
}

#[test]
fn requests_without_a_trace_have_only_the_spans_under_them() {
    let mut lines = vec![
        span("mailer", "first", 1, None, 0, 100),
        span("mailer", "read", 2, Some(1), 10, 50),
        span("mailer", "parse", 3, Some(2), 20, 30),
        span("mailer", "second", 4, None, 0, 90),
        span("mailer", "write", 5, Some(4), 0, 90),
    ];
    for line in &mut lines {
        line.trace = None;
    }
    let answer = answer(lines, &[], 200);
    let shares: Vec<_> = answer.slow.iter().map(|slow| told(&slow.shares)).collect();
    let first = vec![("mailer", "first", 60), ("mailer", "read", 30), ("mailer", "parse", 10)];
    assert_eq!(shares, [first, vec![("mailer", "write", 90)]]);
}

#[test]
fn spans_with_a_caller_in_the_logs_crowd_out_no_request() {
    let mut lines = vec![
        span("store", "batch", 1, None, 0, 900),
        // Its caller is in no log
        in_trace(span("mailer", "real", 20, Some(99), 0, 50), 2),
    ];
    lines.extend((2..=6).map(|id| span("mailer", "part", id, Some(1), 0, 800)));
    let answer = answer(lines, &["mailer"], 2);
    assert_eq!(names(&answer), ["real"]);
    assert_eq!(answer.gaps, []);
}

#[test]
fn a_total_that_was_not_counted_is_not_told() {
    let lines: Vec<Line> = (1..=10_001_u64)
        .map(|n| {
            let mut line = span("mailer", "called", 1, Some(1), 0, 100);
            line.span = Some(SpanId(n.to_be_bytes()));
            line.parent = Some(SpanId((!n).to_be_bytes()));
            line.trace = Some(TraceId(u128::from(n).to_be_bytes()));
            line
        })
        .collect();
    let answer = answer(lines, &[], 2);
    assert_eq!(answer.slow.len(), 2);
    let cut = |what: &str, given: u64, of: Option<u64>| Gap::Cut {
        what: what.to_owned(),
        given: Count::new(given),
        of: of.map(Count::new),
    };
    let expected = [
        cut("slow requests", 2, None),
        cut("spans with an unknown caller read", 10_000, Some(10_001)),
    ];
    assert_eq!(answer.gaps, expected);
}

/// A source that counts how often it is read and loses one record more each time.
struct Counted {
    source: FakeSource,
    scans: Cell<u64>,
    has_links: bool,
}

impl Source for Counted {
    fn scan(&self, scan: Scan<'_>, each: &mut Each<'_>) -> Vec<Gap> {
        self.scans.set(self.scans.get().checked_add(1).unwrap());
        self.source.scan(scan, each);
        vec![Gap::Lost {
            place: line(0, "mailer", Level::Info, "").place,
            by: LostBy::Buffer,
            count: Count::new(self.scans.get()),
        }]
    }

    fn has_links(&self) -> bool {
        self.has_links
    }

    fn begins(&self) -> Vec<Begin> {
        Vec::new()
    }
}

/// How often `lines` are read for the slow requests of `units`, and the answer.
fn scans(lines: Vec<Line>, units: &[&str]) -> (u64, Answer) {
    let source = Counted {
        source: FakeSource::new(lines),
        scans: Cell::new(0),
        has_links: true,
    };
    let answer = answer_of(&source, units, 200);
    (source.scans.get(), answer)
}

#[test]
fn the_logs_are_read_twice_only_for_a_filter_and_a_loss_is_told_once() {
    let lines = vec![
        span("mailer", "send", 1, None, 0, 100),
        span("store", "read", 2, Some(1), 20, 80),
    ];
    let (once, all) = scans(lines.clone(), &[]);
    let (twice, of_mailer) = scans(lines, &["mailer"]);
    assert_eq!((once, twice), (1, 2));
    assert_eq!(all, of_mailer, "one reading finds what two find");
    assert_eq!(all.gaps.len(), 1, "{:?}", all.gaps);
}

#[test]
fn a_source_without_spans_is_not_read() {
    let source = Counted {
        source: FakeSource::new(vec![line(10, "mailer", Level::Info, "sent")]),
        scans: Cell::new(0),
        has_links: false,
    };
    let answer = answer_of(&source, &[], 200);
    assert_eq!((source.scans.get(), answer.slow.len()), (0, 0));
}
