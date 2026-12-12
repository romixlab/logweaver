//! The layer form: stacked with `fmt` over a Registry, each with its own filter; budgets and boosts as in the
//! subscriber; spans across threads; what a warm span allocates.

use std::io;
use std::sync::{Arc, Mutex};
use std::thread;

use exact_units::{Bytes, Millis};
use logweaver_marks::fakes::Owned;
use logweaver_marks::{Boost, Drain, FilterOrigin, boost, end_boost, set_target_budget};
use logweaver_marks::{Filter, Level, set_filter};
use logweaver_testkit::alloc::allocations;
use tracing_subscriber::layer::SubscriberExt;

use crate::{arg, drained, name, named, text};

/// What the fmt layer printed.
#[derive(Clone, Default)]
struct Printed(Arc<Mutex<Vec<u8>>>);

#[cfg(test)]
impl Printed {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }

    /// The lines printed that contain `part`.
    fn lines_with(&self, part: &str) -> usize {
        self.text().lines().filter(|line| line.contains(part)).count()
    }
}

#[cfg(test)]
impl io::Write for Printed {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Installs a Registry with the fmt layer, which prints every level, and the marks' layer as the process's default.
#[cfg(test)]
fn install_stack() -> Printed {
    let printed = Printed::default();
    let writer = printed.clone();
    let fmt = tracing_subscriber::fmt::layer()
        .without_time()
        .with_writer(move || writer.clone());
    let subscriber = tracing_subscriber::registry()
        .with(fmt)
        .with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(subscriber).unwrap();
    printed
}

#[test]
fn fmt_prints_and_the_layer_records_the_same_spans_and_events() {
    let printed = install_stack();
    set_filter(Filter::up_to(Level::Debug));
    {
        let _read = tracing::info_span!("read", piece = 7_u64).entered();
        tracing::debug!(bytes = 4096_u64, "read a piece");
        drop(tracing::debug_span!("check").entered());
    }
    assert_eq!(printed.lines_with("read a piece"), 1, "fmt printed: {}", printed.text());
    assert!(
        printed.text().contains("read{piece=7}"),
        "in its span: {}",
        printed.text()
    );

    let sink = drained();
    let got: Vec<(&str, u16)> = sink.marks.iter().map(|m| (name(m), m.depth)).collect();
    let event = "event crates/logweaver_tracing/tests/it/layer.rs";
    let want = [(event, 1), ("check", 1), ("read", 0)];
    let got: Vec<(&str, u16)> = got
        .into_iter()
        .map(|(n, d)| (if n.starts_with("event ") { event } else { n }, d))
        .collect();
    assert_eq!(got, want, "the event and the inner span inside read");
    let read = named(&sink, "read");
    assert_eq!(arg(read.first().unwrap(), "piece"), Some(&Owned::U64(7)), "its value");
    let event = sink.marks.first().unwrap();
    assert_eq!(arg(event, "bytes"), Some(&Owned::U64(4096)), "the event's value");
    assert_eq!(text(arg(event, "message")), Some("read a piece"), "and its message");
}

#[test]
fn the_marks_filter_is_the_layers_own_and_leaves_fmt_whole() {
    let printed = install_stack();
    set_filter(Filter::OFF);
    tracing::info!(target: "app", "while off");
    tracing::trace!(target: "ww_tape::read", "fine");
    assert!(drained().marks.is_empty(), "the layer recorded nothing");
    assert_eq!(printed.lines_with("while off"), 1, "fmt printed it");
    assert_eq!(printed.lines_with("fine"), 1, "and the trace event");

    set_filter("ww_tape=debug".parse().unwrap());
    for _ in 0..2 {
        tracing::info!(target: "app", "app event");
        tracing::debug!(target: "ww_tape::read", "debug read");
        tracing::trace!(target: "ww_tape::read", "trace read");
        drop(tracing::debug_span!(target: "ww_tape::write", "write").entered());
    }
    let sink = drained();
    let messages: Vec<&str> = sink.marks.iter().filter_map(|m| text(arg(m, "message"))).collect();
    assert_eq!(
        messages,
        ["debug read", "debug read"],
        "the replace turned ww_tape's debug on"
    );
    assert_eq!(named(&sink, "write").len(), 2, "and its spans");
    assert_eq!(
        printed.lines_with("app event"),
        2,
        "fmt printed what the marks' filter left out"
    );
    assert_eq!(printed.lines_with("trace read"), 2, "every level");
}

#[test]
fn a_budget_drops_a_flooding_targets_records_and_fmt_prints_them() {
    const FLOOD: usize = 20_000;
    let printed = install_stack();
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(Some(Bytes::new(32 << 10)));
    for i in 0..FLOOD {
        tracing::info!(target: "flood", i);
    }
    tracing::info!(target: "quiet", "after the flood");
    let sink = drained();
    let kept = sink.marks.iter().filter(|m| arg(m, "i").is_some()).count();
    assert!(kept < FLOOD / 2, "past the budget dropped: {kept} of {FLOOD} kept");
    let over: Vec<_> = sink.over_budget.iter().filter(|o| o.target == "flood").collect();
    let dropped: u64 = over.iter().map(|o| o.dropped.get()).sum();
    assert_eq!(
        dropped,
        u64::try_from(FLOOD.checked_sub(kept).unwrap()).unwrap(),
        "each drop counted for its target"
    );
    assert_eq!(
        text(arg(sink.marks.last().unwrap(), "message")),
        Some("after the flood")
    );
    assert_eq!(printed.lines_with("flood: i="), FLOOD, "fmt printed every one");
}

#[test]
fn a_boost_raises_the_layers_level_until_it_ends() {
    install_stack();
    set_filter(Filter::up_to(Level::Info));
    let fine = || tracing::trace!(target: "ww_tape::read", "fine");
    fine();
    let raise = Boost::everywhere("ww_tape=trace".parse().unwrap(), Millis::new(60_000));
    let id = boost(raise).unwrap();
    fine();
    assert!(end_boost(id, FilterOrigin::Call), "ended");
    fine();
    let sink = drained();
    let recorded = sink
        .marks
        .iter()
        .filter(|m| text(arg(m, "message")) == Some("fine"))
        .count();
    assert_eq!(recorded, 1, "only while the boost was in force");
}

#[test]
fn a_span_made_in_a_span_and_entered_on_another_thread_names_its_parent() {
    install_stack();
    set_filter(Filter::up_to(Level::Trace));
    let request = tracing::info_span!("request").entered();
    let work = tracing::info_span!("work", n = 7_u64, later = tracing::field::Empty);
    let ran = thread::scope(|scope| {
        scope
            .spawn(|| {
                work.record("later", "set there");
                drop(work.enter());
                let explicit = tracing::info_span!(parent: request.id(), "explicit");
                drop(explicit.enter());
                tracing::info!(parent: request.id(), "told");
            })
            .join()
    });
    assert!(ran.is_ok(), "the thread ran");
    drop(work);
    drop(request);
    let sink = drained();
    let request = named(&sink, "request").into_iter().next().unwrap();
    let work = named(&sink, "work").into_iter().next().unwrap();
    assert_ne!(work.id.thread, request.id.thread, "work ran on another thread");
    assert_eq!(work.cause, Some(request.id), "its contextual parent is its cause");
    assert_eq!(arg(work, "n"), Some(&Owned::U64(7)), "its value from its creation");
    assert_eq!(
        text(arg(work, "later")),
        Some("set there"),
        "and the one recorded there"
    );
    let explicit = named(&sink, "explicit").into_iter().next().unwrap();
    assert_eq!(explicit.cause, Some(request.id), "an explicit parent is the cause");
    let told: Vec<_> = sink.marks.iter().filter(|m| name(m).starts_with("event ")).collect();
    assert_eq!(
        told.first().unwrap().cause,
        Some(request.id),
        "an event's explicit parent"
    );
    assert_eq!(logweaver_tracing::counts().spans_lost.get(), 0);
}

#[test]
fn a_stack_without_fmt_allocates_once_per_warm_span_for_its_extension() {
    let subscriber = tracing_subscriber::registry().with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(subscriber).unwrap();
    set_filter(Filter::up_to(Level::Trace));
    let painted = |lane: u64| tracing::trace!(lane, "painted");
    let frame = |n: u64| {
        let _frame = tracing::info_span!("frame", n).entered();
        (0..10).for_each(painted);
    };
    frame(0);
    Drain::new().drain(&mut logweaver_marks::fakes::Collect::default());

    let before = allocations();
    for n in 1..=100 {
        frame(n);
    }
    let after = allocations();
    assert_eq!(
        after.get().checked_sub(before.get()).unwrap(),
        100,
        "one allocation a span: the Registry boxes each extension"
    );
    let before = allocations();
    (0..100).for_each(painted);
    assert_eq!(allocations(), before, "an event allocates nothing");
}
