//! Budgets per target: a flooding target loses its records past the budget, the others keep theirs.

use exact_units::{Bytes, Count};
use logweaver_marks::fakes::Collect;
use logweaver_marks::{
    BUDGET_INTERVAL, Callsite, Drain, Filter, Level, OverBudget, TARGET_BUDGET_DEFAULT, instant, set_filter,
    set_target_budget, span, target_budget,
};

static FLOOD: Callsite = Callsite::span("test.flood").at("app::verbose", file!(), line!());
static QUIET: Callsite = Callsite::span("test.quiet").at("app::quiet", file!(), line!());
static OTHER: Callsite = Callsite::instant("test.other").at("app::other", file!(), line!());

/// Bytes of a record without arguments or a cause in a thread's buffer.
const RECORD: usize = 32;

/// The budget of these tests: far below the default thread buffer, so that the buffer drops nothing.
const BUDGET: Bytes<u32> = Bytes::new(32 << 10);

#[test]
fn a_flooding_target_loses_its_records_past_the_budget_and_the_others_keep_theirs() {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(Some(BUDGET));
    let (flood, quiet, other) = (20_000_usize, 500_usize, 500_usize);
    let other_thread = std::thread::spawn(move || {
        for _ in 0..other {
            instant(&OTHER);
        }
    });
    for i in 0..flood {
        drop(span(&FLOOD));
        if i % (flood / quiet) == 0 {
            drop(span(&QUIET));
        }
    }
    other_thread.join().unwrap();
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);

    assert_eq!(sink.of_callsite(&QUIET).count(), quiet, "the quiet target is whole");
    assert_eq!(
        sink.of_callsite(&OTHER).count(),
        other,
        "the other thread's target is whole"
    );
    assert!(
        sink.threads.iter().all(|(_, _, dropped)| dropped.get() == 0),
        "no buffer was full: {:?}",
        sink.threads
    );
    let kept = sink.of_callsite(&FLOOD).count();
    // The flood may cross into a second interval, which grants the budget again.
    let budgets = usize::try_from(BUDGET.get()).unwrap() / RECORD;
    assert!(
        (budgets - budgets / 8..=2 * budgets).contains(&kept),
        "about a budget of the flood kept: {kept} of {flood}, a budget holds {budgets}"
    );
    assert_eq!(
        sink.over_budget,
        [OverBudget {
            target: "app::verbose",
            dropped: Count::new(u64::try_from(flood - kept).unwrap()),
            bytes: Bytes::new(u64::try_from((flood - kept) * RECORD).unwrap()),
        }],
        "the flood's drops, once, by target"
    );
}

#[test]
fn drops_are_handed_by_the_drain_after_them() {
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(Some(Bytes::new(u32::try_from(64 * RECORD).unwrap())));
    let mut drain = Drain::new();
    let mut first = Collect::default();
    for _ in 0..1000 {
        drop(span(&FLOOD));
    }
    drain.drain(&mut first);
    assert_eq!(first.over_budget.len(), 1, "the first drain hands the drops");
    let mut second = Collect::default();
    drain.drain(&mut second);
    assert_eq!(second.over_budget, Vec::<OverBudget>::new(), "handed once");
}

#[test]
fn no_budget_keeps_every_record() {
    assert_eq!(target_budget(), Some(TARGET_BUDGET_DEFAULT), "a budget by default");
    assert_eq!(BUDGET_INTERVAL.get(), 1000);
    set_filter(Filter::up_to(Level::Trace));
    set_target_budget(None);
    let flood = 5_000_usize;
    for _ in 0..flood {
        drop(span(&FLOOD));
    }
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    assert_eq!(sink.of_callsite(&FLOOD).count(), flood);
    assert_eq!(sink.over_budget, Vec::<OverBudget>::new(), "nothing over a budget");
}
