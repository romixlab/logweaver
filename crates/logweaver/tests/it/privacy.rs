//! Who sees a field's values: secrets in no output whoever set them, private values in the run alone, rules by name.

use exact_units::{Count, Secs};
use logweaver::{Echo, PrivacyRules, Repeats, Settings, Setup};
use logweaver_core::{CallsiteDefOwned, Privacy, SECRET_SHOWN};
use logweaver_marks::{
    ArgKind, AsyncSpan, Callsite, Drain, Field, Filter, Level, async_span, async_span_with, end_span, event, info,
    instant, kind, set_filter, span, span_with,
};
use logweaver_testkit::file::folder_holds;
use logweaver_testkit::out::Out;
use shrink_wrap::prelude::*;

use crate::common::{finish, memory_writer, named};

/// The value of each secret field.
pub const SECRET: &str = "kestrel-4417-token";
/// A value the run keeps: the search that must not find [`SECRET`] finds it.
pub const KEPT: &str = "wren-2093-label";

/// A callsite made by hand, whose secret field its caller sets.
static BY_HAND: Callsite = Callsite::instant("by.hand")
    .with_message("by hand {token}")
    .with_fields(&[
        Field::new("token", ArgKind::Any).with_privacy(Privacy::Secret),
        Field::new("label", ArgKind::Str).with_privacy(Privacy::Private),
    ]);

/// A span's callsite made by hand, of the fields of [`BY_HAND`].
static SPAN_BY_HAND: Callsite = Callsite::span("span.by_hand").with_fields(&[
    Field::new("token", ArgKind::Str).with_privacy(Privacy::Secret),
    Field::new("label", ArgKind::Str).with_privacy(Privacy::Private),
]);

/// The rule for the fields that [`set_secrets_by_hand`] leaves unmarked.
pub fn password_rule() -> PrivacyRules {
    PrivacyRules::new().field("password", Privacy::Secret)
}

/// Sets a secret field in each way the macros do not see, and each time a private one beside it; a writer needs
/// [`password_rule`]. The async span returned was opened with one, so its listing holds it.
pub fn set_secrets_by_hand() -> AsyncSpan {
    instant(&BY_HAND).str(0, SECRET).str(1, KEPT).str(0, SECRET);
    instant(&BY_HAND).bytes(0, SECRET.as_bytes()).str(1, KEPT);
    drop(span_with(&SPAN_BY_HAND, |m| {
        m.str(0, SECRET).str(1, KEPT);
    }));
    async_span_with(&SPAN_BY_HAND, |m| {
        m.str(0, SECRET).str(1, KEPT);
    })
    .end();
    drop(span!("thread.rule", password = SECRET, label: str private = KEPT));
    async_span!("async.rule", password = SECRET, label: str private = KEPT).end();
    let mut open = span!("thread.span", token: str secret = _, label: str private = KEPT);
    open.field::<kind::Str, _>("token", SECRET);
    drop(open);
    let ended = span!("thread.end", token: str secret = _);
    end_span!(ended, token: str = SECRET);
    let ended = async_span!("async.end", token: str secret = _, label: str private = KEPT);
    end_span!(ended, token = SECRET);
    let mut waiting = async_span!("async.open", password = SECRET, token: str secret = _, label: str private = KEPT);
    waiting.field::<kind::Str, _>("token", SECRET);
    waiting
}

#[test]
fn a_secret_set_by_hand_is_in_neither_the_files_nor_the_echo() {
    let root = tempfile::tempdir().unwrap();
    let (out, gate) = Out::open();
    let producer = logweaver::Producer::new("app", "app_package", "1.0.0");
    let logging = Setup::new(root.path().join("app"), producer)
        .filter(Filter::up_to(Level::Trace))
        .privacy(password_rule())
        .echo(Echo::to(Level::Trace, out).spans(true).show_unmarked(true))
        .start()
        .unwrap();
    info!("sign in {token}", token: str secret = SECRET, label: str private = KEPT);
    let waiting = set_secrets_by_hand();
    logging.finish().unwrap();
    drop(waiting);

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
    for line in [
        "INFO it::privacy: sign in <secret> label=<text, 15 bytes>\n",
        "by hand <secret> label=<text, 15 bytes>\n",
        "thread.end token=<secret> elapsed=",
    ] {
        assert!(text.contains(line), "{line} in {text}");
    }
}

#[test]
fn the_other_fields_of_a_record_stay_when_a_secret_is_left_out() {
    set_filter(Filter::up_to(Level::Trace));
    let mut writer = memory_writer(Settings::default());
    instant(&BY_HAND).str(0, SECRET).str(1, KEPT);
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    let lanes = read.lanes();
    let (_, _, mark) = lanes.first().unwrap().items.first().unwrap();
    let args: Vec<_> = logweaver_core::Args::new(&mark.args).map(Result::unwrap).collect();
    assert_eq!(args.len(), 1, "{args:?}");
    let label = args.first().unwrap();
    assert_eq!((label.field, label.value), (1, logweaver_core::Value::Str(KEPT)));
    assert!(!mark.args_lost, "left out on purpose, not lost");
}

/// The privacy each field of `def` is defined with.
fn marks(def: &CallsiteDefOwned) -> Vec<(&str, Privacy)> {
    def.fields.iter().map(|f| (f.name.as_str(), f.privacy)).collect()
}

#[test]
fn a_rule_marks_unmarked_fields_and_only_a_secret_one_overrides_a_mark() {
    set_filter(Filter::up_to(Level::Trace));
    let rules = PrivacyRules::new()
        .field("state", Privacy::Plain)
        .field("password", Privacy::Private)
        .field("password", Privacy::Secret)
        .field("password", Privacy::Plain);
    let (out, gate) = Out::open();
    let mut writer = memory_writer(Settings::default())
        .privacy(rules)
        .echo(Echo::to(Level::Info, out))
        .unwrap();
    event!("unmarked", state = "ready", password = SECRET, other = KEPT);
    event!("marked", state: str private = KEPT, password: str plain = SECRET);
    Drain::new().drain(&mut writer);
    let read = finish(writer);

    let defs = read.callsites();
    assert_eq!(
        marks(named(&defs, "unmarked")),
        [
            ("state", Privacy::Plain),
            ("password", Privacy::Secret),
            ("other", Privacy::Unmarked)
        ]
    );
    assert_eq!(
        marks(named(&defs, "marked")),
        [("state", Privacy::Private), ("password", Privacy::Secret)]
    );
    for lane in read.lanes() {
        for (_, _, mark) in lane.items {
            let bytes = mark.to_ww_bytes_owned().unwrap();
            assert!(
                !bytes.windows(SECRET.len()).any(|held| held == SECRET.as_bytes()),
                "{mark:?}"
            );
        }
    }
    assert_eq!(
        gate.text(),
        "INFO it::privacy: unmarked state=ready password=<secret> other=<text, 15 bytes>\n\
         INFO it::privacy: marked state=<text, 15 bytes> password=<secret>\n"
    );
}

#[test]
fn rules_that_matched_no_field_are_named() {
    set_filter(Filter::up_to(Level::Trace));
    let rules = password_rule()
        .field("pass_word", Privacy::Secret)
        .field("state", Privacy::Private);
    let mut writer = memory_writer(Settings::default()).privacy(rules);
    assert_eq!(writer.unmatched_rules(), ["pass_word", "password", "state"]);
    event!("signed in", password = SECRET, state: str plain = "ready");
    Drain::new().drain(&mut writer);
    assert_eq!(
        writer.unmatched_rules(),
        ["pass_word"],
        "a field with a mark of its own is found too"
    );
    drop(finish(writer));
}

#[test]
fn the_guard_names_the_rules_that_matched_no_field() {
    let root = tempfile::tempdir().unwrap();
    let (out, gate) = Out::open();
    let producer = logweaver::Producer::new("app", "app_package", "1.0.0");
    let logging = Setup::new(root.path().join("app"), producer)
        .filter(Filter::up_to(Level::Trace))
        .privacy(password_rule().field("pass_word", Privacy::Secret))
        .echo(Echo::to(Level::Info, out))
        .start()
        .unwrap();
    info!("sign in", password = SECRET);
    gate.wait_lines(Count::new(1));
    assert_eq!(logging.unmatched_rules(), ["pass_word"]);
    logging.finish().unwrap();
}

#[test]
fn a_count_line_and_the_line_before_it_hold_no_hidden_value() {
    set_filter(Filter::up_to(Level::Trace));
    let (out, gate) = Out::open();
    let one_then_end = Repeats {
        first: Count::new(1),
        every: Secs::new(u32::MAX),
    };
    let mut writer = memory_writer(Settings::default())
        .privacy(password_rule())
        .echo(Echo::to(Level::Info, out).show_unmarked(true).repeats(one_then_end))
        .unwrap();
    for _ in 0..3 {
        info!("sign in {label} {password}", label: str private = KEPT, password = SECRET);
    }
    Drain::new().drain(&mut writer);
    drop(finish(writer));
    assert_eq!(
        gate.text(),
        "INFO it::privacy: sign in <text, 15 bytes> <secret>\n\
         INFO it::privacy: sign in {label} {password} repeated=2\n"
    );
}

#[test]
fn the_echo_shows_unmarked_values_only_when_asked() {
    set_filter(Filter::up_to(Level::Trace));
    let line = |echo: fn(Echo) -> Echo| {
        let (out, gate) = Out::open();
        let mut writer = memory_writer(Settings::default())
            .echo(echo(Echo::to(Level::Info, out)))
            .unwrap();
        info!(
            "read {lane}",
            lane = "a b",
            raw: bytes = &[1_u8, 0xab][..],
            count = 3_u64,
            path: str private = "/srv/a",
            turns: u64 private = 7,
            state: str plain = "ready",
            token: u64 secret = 9,
        );
        Drain::new().drain(&mut writer);
        drop(finish(writer));
        gate.text()
    };
    let marked = |turns: &str| format!("count=3 path=<text, 6 bytes> turns={turns} state=ready token={SECRET_SHOWN}\n");
    let number = logweaver_core::Shape::of(logweaver_core::Value::U64(7)).to_string();
    assert_eq!(
        line(|echo| echo),
        format!(
            "INFO it::privacy: read <text, 3 bytes> raw=<binary, 2 bytes> {}",
            marked(&number)
        )
    );
    assert_eq!(
        line(|echo| echo.show_unmarked(true)),
        format!("INFO it::privacy: read a b raw=0x01ab {}", marked(&number))
    );
}

#[test]
fn a_rule_for_texts_rewrites_them_in_the_files_and_the_echo_whatever_the_fields_name() {
    let root = tempfile::tempdir().unwrap();
    let (out, gate) = Out::open();
    let producer = logweaver::Producer::new("app", "app_package", "1.0.0");
    let rules = PrivacyRules::new().texts(|text| text.contains(SECRET).then(|| text.replace(SECRET, "...")));
    let logging = Setup::new(root.path().join("app"), producer)
        .filter(Filter::up_to(Level::Trace))
        .privacy(rules)
        .echo(Echo::to(Level::Trace, out).spans(true).show_unmarked(true))
        .start()
        .unwrap();
    let said = format!("GET /a?key={SECRET}: refused");
    event!("texts.event", said: str plain = said.as_str(), label: str private = KEPT, count = 7);
    drop(span!("texts.span", said = said.as_str()));
    let open = async_span!("texts.open", said = said.as_str(), label: str private = KEPT);
    logging.finish().unwrap();
    drop(open);

    let holds = |wanted: &str| folder_holds(root.path(), wanted.as_bytes()).unwrap();
    assert!(holds(KEPT), "a text the rule keeps is written as it is");
    assert!(holds("GET /a?key=...: refused"), "the rest of a rewritten text stays");
    assert!(!holds(SECRET), "no file holds it");
    let text = gate.text();
    assert!(!text.contains(SECRET), "{text}");
    assert!(text.contains("key=...: refused") && text.contains("count=7"), "{text}");
}

#[test]
fn a_text_made_too_long_to_save_is_left_out_and_told() {
    set_filter(Filter::up_to(Level::Trace));
    let rules = PrivacyRules::new().texts(|text| (text == SECRET).then(|| "x".repeat(70_000)));
    let mut writer = memory_writer(Settings::default()).privacy(rules);
    event!("texts.long", said = SECRET, label = KEPT);
    Drain::new().drain(&mut writer);
    let read = finish(writer);
    let lanes = read.lanes();
    let (_, _, mark) = lanes.first().unwrap().items.first().unwrap();
    let args: Vec<_> = logweaver_core::Args::new(&mark.args).map(Result::unwrap).collect();
    assert_eq!(args.len(), 1, "{args:?}");
    assert!(mark.args_lost, "the record says that one is missing");
}
