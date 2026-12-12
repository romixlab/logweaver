//! Beside `tracing`: its events and `log`'s records are each recorded once, nested in one thread's spans.
//!
//! `tracing`'s `log` feature is off here, as turning it on would turn it on for the whole workspace's builds; with it
//! on and a subscriber set, `tracing` hands no event to `log` (its `log-always` feature does).

use logweaver_marks::{Filter, Level, set_filter};
use logweaver_tracing::MarksSubscriber;

use crate::{callsite, drained, install, with_message};

#[test]
fn a_tracing_event_is_recorded_once_and_a_log_record_once() {
    install();
    tracing::subscriber::set_global_default(MarksSubscriber::new()).unwrap();
    set_filter(Filter::up_to(Level::Trace));
    tracing::info_span!("work").in_scope(|| {
        tracing::info!("from tracing");
        log::info!("from log");
    });
    let sink = drained();
    let events: Vec<_> = sink
        .marks
        .iter()
        .filter(|m| callsite(m).name().starts_with("event "))
        .collect();
    assert_eq!(events.len(), 1, "tracing's event, once: {:?}", sink.marks);
    let logs = with_message(&sink, "from log");
    assert_eq!(logs.len(), 1, "the log record, once: {:?}", sink.marks);
    assert_eq!(logs.first().unwrap().depth, 1, "inside tracing's span");
    let from_tracing_via_log = sink
        .marks
        .iter()
        .filter(|m| callsite(m).message() == "from tracing")
        .count();
    assert_eq!(from_tracing_via_log, 0, "tracing's event did not come back through log");
}
