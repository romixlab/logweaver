//! Warm paths allocate nothing: a mark once its thread marked, a drain once it saw every thread.

use logweaver_marks::{
    ArgKind, Callsite, Drain, Field, Filter, Level, Records, Sink, ThreadInfo, instant, set_filter, span,
};
use logweaver_testkit::alloc::allocations;

static FRAME: Callsite = Callsite::span("test.frame").with_fields(&[Field::new("n", ArgKind::U64)]);
static PIXEL: Callsite = Callsite::instant("test.pixel").with_fields(&[Field::new("name", ArgKind::Str)]);

/// Counts the records it is handed, allocating nothing.
#[derive(Default)]
struct Tally {
    records: usize,
}

impl Sink for Tally {
    fn callsite(&mut self, _id: logweaver_marks::CallsiteId, _callsite: &'static Callsite) {}

    fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
        self.records = self.records.saturating_add(records.count());
    }

    fn gauge(&mut self, _at: exact_units::Nanos<u64>, _name: &'static str, _value: i64) {}
}

fn frame(n: u64) {
    let mut frame = span(&FRAME);
    frame.u64(0, n);
    for _ in 0..10 {
        instant(&PIXEL).str(0, "lit");
    }
}

#[test]
fn a_warm_frame_and_a_warm_drain_allocate_nothing() {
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
    assert_eq!(tally.records, 101 * 11, "every record was handed on");
}
