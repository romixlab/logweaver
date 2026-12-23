//! Events as instants: their values, messages and the text limit.

use logweaver_marks::MarkKind;
use logweaver_marks::fakes::Owned;
use logweaver_marks::{Filter, Level, set_filter};
use logweaver_tracing::{TEXT_MAX, counts};

use crate::{arg, drained, install, name, text};

#[test]
fn an_event_is_an_instant_in_its_span() {
    install();
    set_filter(Filter::up_to(Level::Debug));
    tracing::info_span!("span").in_scope(|| {
        tracing::warn!(piece = 3_u64, "read {} bytes", 4096);
        tracing::trace!("too fine");
    });
    let sink = drained();
    let events: Vec<_> = sink.marks.iter().filter(|m| name(m).starts_with("event ")).collect();
    assert_eq!(events.len(), 1, "the trace event is above the level: {events:?}");
    let event = events.first().unwrap();
    assert_eq!(event.start, event.end, "an instant");
    assert_eq!(event.depth, 1, "inside the span");
    let callsite = logweaver_marks::callsite(event.callsite).unwrap();
    assert_eq!(callsite.kind(), MarkKind::Instant, "an instant's callsite");
    assert_eq!(callsite.level(), Level::Warn, "its level");
    assert_eq!(callsite.message(), "{message}", "its text is the line's message");
    assert_eq!(arg(event, "piece"), Some(&Owned::U64(3)), "its value");
    assert_eq!(
        arg(event, "message"),
        Some(&Owned::Str("read 4096 bytes".to_owned())),
        "its message, formatted"
    );
}

#[test]
fn a_long_text_is_cut_and_counted() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let long = "é".repeat(100);
    tracing::info!(text = %long);
    let sink = drained();
    let event = sink.marks.first().unwrap();
    let text = text(arg(event, "text")).unwrap();
    let max = usize::from(TEXT_MAX.get());
    assert!(
        text.len() <= max && text.len() > max.saturating_sub(2),
        "cut at {max} bytes: {}",
        text.len()
    );
    assert!(long.starts_with(text), "on a character boundary");
    assert_eq!(counts().text_cut.get(), 1, "counted");
}

#[test]
fn an_error_is_kept_with_its_causes() {
    #[derive(Debug)]
    struct Turn(std::io::Error);
    impl std::fmt::Display for Turn {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the turn failed")
        }
    }
    impl std::error::Error for Turn {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    install();
    set_filter(Filter::up_to(Level::Trace));
    let cause = "é".repeat(2000);
    let failed = Turn(std::io::Error::other(cause.clone()));
    let error: &(dyn std::error::Error + 'static) = &failed;
    tracing::error!(error);
    let sink = drained();
    let event = sink.marks.first().unwrap();
    assert_eq!(
        text(arg(event, "error")),
        Some(format!("the turn failed: {cause}").as_str()),
        "the cause whole behind the error"
    );
    assert_eq!(counts().text_cut.get(), 0, "nothing cut");
}
