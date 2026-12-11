//! Warm spans and events allocate nothing.

use logweaver_marks::{CallsiteId, Drain, Records, Sink, ThreadInfo};
use logweaver_marks::{Filter, Level, set_filter};
use logweaver_testkit::alloc::allocations;

use crate::install;

/// Counts the records it is handed, allocating nothing.
#[derive(Default)]
struct Tally {
    records: usize,
}

impl Sink for Tally {
    fn callsite(&mut self, _id: CallsiteId, _callsite: &'static logweaver_marks::Callsite) {}

    fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
        self.records = self.records.saturating_add(records.count());
    }

    fn gauge(&mut self, _at: exact_units::Nanos<u64>, _name: &'static str, _value: i64) {}
}

fn frame(n: u64) {
    let _frame = tracing::info_span!("frame", n).entered();
    for lane in 0..10_u64 {
        let _lane = tracing::debug_span!("lane", lane, name = "lit").entered();
        tracing::trace!(lane, "painted");
    }
}

#[test]
fn warm_spans_events_and_drains_allocate_nothing() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    let mut tally = Tally::default();
    frame(0);
    drain.drain(&mut tally);

    let before = allocations();
    for n in 1..=100 {
        frame(n);
        drain.drain(&mut tally);
    }
    let after = allocations();
    assert_eq!(after, before, "100 warm frames and drains allocated nothing");
    drop(std::hint::black_box(Vec::<u8>::with_capacity(1)));
    assert!(allocations() > after, "the counter counts this thread's allocations");
    assert_eq!(tally.records, 101 * 21, "every record was handed on");
}
