//! The layer forms: stacked with `fmt` over a Registry, the marks' filter the stack's global filter or the layer's
//! own; filter replaces and boosts in both; budgets as in the subscriber; spans across threads; a warm span allocates
//! nothing.

use std::io;
use std::sync::{Arc, Mutex};
use std::thread;

use exact_units::{Bytes, Millis};
use logweaver_marks::fakes::Owned;
use logweaver_marks::{Boost, Drain, FilterOrigin, boost, end_boost, set_target_budget};
use logweaver_marks::{Filter, Level, set_filter};
use logweaver_testkit::alloc::allocations;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::LookupSpan;

use crate::{arg, drained, name, named, text};

/// The value of the last field of `mark`, past the room of 128 bytes.
#[cfg(test)]
fn last(sink: &logweaver_marks::fakes::Collect) -> Option<&str> {
    text(arg(sink.marks.first()?, "reason"))
}

#[test]
fn an_info_event_keeps_every_field_when_the_layer_is_told_to() {
    let stack = tracing_subscriber::registry().with(logweaver_tracing::layer().long_events(Level::Info));
    tracing::subscriber::set_global_default(stack).unwrap();
    set_filter(Filter::up_to(Level::Debug));
    let step = "s".repeat(300);
    tracing::info!(step, reason = "refused", "the step ended");
    let sink = drained();
    assert_eq!(last(&sink), Some("refused"));
    assert_eq!(text(arg(sink.marks.first().unwrap(), "step")), Some(step.as_str()));
    tracing::debug!(step, reason = "refused", "the step ended");
    assert_eq!(last(&drained()), None, "a debug event keeps its 128 bytes");
}

#[test]
fn an_info_event_keeps_128_bytes_unless_told_otherwise() {
    let stack = tracing_subscriber::registry().with(logweaver_tracing::layer());
    tracing::subscriber::set_global_default(stack).unwrap();
    set_filter(Filter::up_to(Level::Info));
    tracing::info!(step = "s".repeat(300), reason = "refused", "the step ended");
    assert_eq!(last(&drained()), None);
}

/// What the fmt layer printed.
#[derive(Clone, Default)]
pub(crate) struct Printed(Arc<Mutex<Vec<u8>>>);

#[cfg(test)]
impl Printed {
    pub(crate) fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }

    /// The lines printed that contain `part`.
    pub(crate) fn lines_with(&self, part: &str) -> usize {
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

/// The form of the marks' layer a stack holds, and where.
#[derive(Clone, Copy)]
enum Form {
    /// `layer()` above fmt: the marks' filter is the stack's.
    Global,
    /// `layer()` below fmt, nearer the Registry.
    GlobalUnderFmt,
    /// `layer_own_filter()` above fmt: the marks' filter is the layer's alone.
    OwnFilter,
}

/// A fmt layer that prints every level into `printed`.
#[cfg(test)]
pub(crate) fn fmt_into<S>(printed: Printed) -> impl Layer<S>
where
    S: tracing::Subscriber + for<'a> LookupSpan<'a>,
{
    tracing_subscriber::fmt::layer()
        .without_time()
        .with_writer(move || printed.clone())
}

/// Installs a Registry with the fmt layer, which prints every level, and the marks' layer in `form` as the process's
/// default.
#[cfg(test)]
fn install_stack(form: Form) -> Printed {
    use tracing::subscriber::set_global_default;
    let printed = Printed::default();
    let fmt = printed.clone();
    let registry = tracing_subscriber::registry();
    match form {
        Form::Global => set_global_default(registry.with(fmt_into(fmt)).with(logweaver_tracing::layer())),
        Form::GlobalUnderFmt => set_global_default(registry.with(logweaver_tracing::layer()).with(fmt_into(fmt))),
        Form::OwnFilter => set_global_default(registry.with(fmt_into(fmt)).with(logweaver_tracing::layer_own_filter())),
    }
    .unwrap();
    printed
}

#[test]
fn fmt_prints_and_the_layer_records_the_same_spans_and_events() {
    fmt_and_marks(Form::Global);
}

#[test]
fn fmt_prints_and_the_layer_behind_its_own_filter_records_the_same() {
    fmt_and_marks(Form::OwnFilter);
}

#[cfg(test)]
fn fmt_and_marks(form: Form) {
    let printed = install_stack(form);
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

/// Events and spans of three targets at three levels, twice.
#[cfg(test)]
fn three_targets() {
    for _ in 0..2 {
        tracing::info!(target: "app", "app event");
        tracing::debug!(target: "ww_tape::read", "debug read");
        tracing::trace!(target: "ww_tape::read", "trace read");
        drop(tracing::debug_span!(target: "ww_tape::write", "write").entered());
    }
}

#[test]
fn the_marks_filter_is_the_stacks_and_fmt_prints_what_it_selects() {
    global_filter(Form::Global);
}

#[test]
fn the_marks_filter_is_the_stacks_with_the_layer_under_fmt() {
    global_filter(Form::GlobalUnderFmt);
}

#[cfg(test)]
fn global_filter(form: Form) {
    let printed = install_stack(form);
    set_filter(Filter::OFF);
    three_targets();
    assert!(drained().marks.is_empty(), "the layer recorded nothing");
    assert_eq!(printed.text(), "", "and fmt printed nothing");

    set_filter("ww_tape=debug".parse().unwrap());
    three_targets();
    let sink = drained();
    let messages: Vec<&str> = sink.marks.iter().filter_map(|m| text(arg(m, "message"))).collect();
    assert_eq!(
        messages,
        ["debug read", "debug read"],
        "the replace turned ww_tape's debug on"
    );
    assert_eq!(named(&sink, "write").len(), 2, "and its spans");
    assert_eq!(
        printed.lines_with("debug read"),
        2,
        "fmt printed the same: {}",
        printed.text()
    );
    assert_eq!(printed.lines_with("app event"), 0, "and nothing the filter left out");
    assert_eq!(printed.lines_with("trace read"), 0, "at no finer level");

    set_filter(Filter::OFF);
    let before = printed.text();
    three_targets();
    assert!(drained().marks.is_empty(), "a replace turned them off again");
    assert_eq!(printed.text(), before, "for fmt as well");
}

#[test]
fn the_marks_filter_is_the_layers_own_and_leaves_fmt_whole() {
    let printed = install_stack(Form::OwnFilter);
    set_filter(Filter::OFF);
    tracing::info!(target: "app", "while off");
    tracing::trace!(target: "ww_tape::read", "fine");
    assert!(drained().marks.is_empty(), "the layer recorded nothing");
    assert_eq!(printed.lines_with("while off"), 1, "fmt printed it");
    assert_eq!(printed.lines_with("fine"), 1, "and the trace event");

    set_filter("ww_tape=debug".parse().unwrap());
    three_targets();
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
    let printed = install_stack(Form::Global);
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
fn a_boost_shows_its_target_in_every_layer_until_it_ends() {
    let printed = boosted(Form::Global);
    assert_eq!(
        printed.lines_with("fine"),
        1,
        "fmt printed it while boosted: {}",
        printed.text()
    );
}

#[test]
fn a_boost_raises_the_level_of_the_layer_behind_its_own_filter() {
    let printed = boosted(Form::OwnFilter);
    assert_eq!(printed.lines_with("fine"), 3, "fmt printed each, by its own filter");
}

/// A trace event of a target past the filter, before, during and after a boost of it: recorded only during.
#[cfg(test)]
fn boosted(form: Form) -> Printed {
    let printed = install_stack(form);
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
    printed
}

#[test]
fn a_span_made_in_a_span_and_entered_on_another_thread_names_its_parent() {
    install_stack(Form::Global);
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
fn a_stack_without_fmt_allocates_nothing_for_a_warm_span() {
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
        after, before,
        "the layer keeps its spans in its own table, never in extensions"
    );
    let before = allocations();
    (0..100).for_each(painted);
    assert_eq!(allocations(), before, "an event allocates nothing");
}
