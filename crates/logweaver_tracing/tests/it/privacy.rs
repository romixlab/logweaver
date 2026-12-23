//! Secrets of `tracing` calls, which carry no mark: rules by field name keep them out of the files and the echo.

use exact_units::Count;
use logweaver::{Echo, PrivacyRules, Producer, Setup};
use logweaver_marks::{Filter, Level, Privacy};
use logweaver_testkit::file::folder_holds;
use logweaver_testkit::out::Out;

use crate::install;

const SECRET: &str = "kestrel-4417-token";
const KEPT: &str = "wren-2093-label";

#[test]
fn a_rule_keeps_a_field_out_of_the_files_and_the_echo() {
    let root = tempfile::tempdir().unwrap();
    install();
    let (out, gate) = Out::open();
    let logging = Setup::new(root.path().join("app"), Producer::new("app", "app_package", "1.0.0"))
        .filter(Filter::up_to(Level::Info))
        .privacy(
            PrivacyRules::new()
                .field("password", Privacy::Secret)
                .field("state", Privacy::Plain),
        )
        .echo(Echo::to(Level::Info, out).spans(true))
        .start()
        .unwrap();
    let call = tracing::info_span!("call", password = SECRET, late = tracing::field::Empty);
    call.record("late", KEPT);
    drop(call);
    tracing::info!(password = SECRET, state = "ready", "opened{}", format_args!("{KEPT}"));
    logging.finish().unwrap();

    assert!(
        folder_holds(root.path(), KEPT.as_bytes()).unwrap(),
        "the search finds what is kept"
    );
    assert!(
        !folder_holds(root.path(), SECRET.as_bytes()).unwrap(),
        "no file holds it"
    );
    let text = gate.text();
    assert!(!text.contains(SECRET) && !text.contains(KEPT), "{text}");
    for shown in ["<text, 21 bytes>", "password=<secret>", "state=ready"] {
        assert!(text.contains(shown), "{shown} in {text}");
    }
}

#[test]
fn a_rule_on_message_hides_the_formatted_text() {
    let root = tempfile::tempdir().unwrap();
    install();
    let (out, gate) = Out::open();
    let logging = Setup::new(root.path().join("app"), Producer::new("app", "app_package", "1.0.0"))
        .filter(Filter::up_to(Level::Info))
        .privacy(PrivacyRules::new().field("message", Privacy::Secret))
        .echo(Echo::to(Level::Info, out).show_unmarked(true))
        .start()
        .unwrap();
    tracing::info!("token {SECRET}, {}", 7);
    tracing::info!("{}", String::from(KEPT).to_uppercase());
    logging.finish().unwrap();

    assert!(
        !folder_holds(root.path(), SECRET.as_bytes()).unwrap(),
        "no file holds it"
    );
    let text = gate.text();
    assert!(!text.contains(SECRET) && text.contains("<secret>"), "{text}");
}

#[test]
fn a_rule_of_one_target_shows_its_messages_and_hides_those_of_others() {
    let root = tempfile::tempdir().unwrap();
    install();
    let (out, gate) = Out::open();
    let logging = Setup::new(root.path().join("app"), Producer::new("app", "app_package", "1.0.0"))
        .filter(Filter::up_to(Level::Info))
        .privacy(
            PrivacyRules::new()
                .field_in("ours", "message", Privacy::Plain)
                .field_in("nowhere", "message", Privacy::Plain),
        )
        .echo(Echo::to(Level::Info, out))
        .start()
        .unwrap();
    tracing::info!(target: "ours::store", "the store opened");
    tracing::info!(target: "theirs", "{}", KEPT);
    gate.wait_lines(Count::new(2));
    assert_eq!(logging.unmatched_rules(), ["message in nowhere"]);
    logging.finish().unwrap();

    let text = gate.text();
    assert!(text.contains("the store opened") && !text.contains(KEPT), "{text}");
}
