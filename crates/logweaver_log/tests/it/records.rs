//! Records as instants: their messages, key-values, callsites and the text limit.

use logweaver_log::MarksLogger;
use logweaver_marks::fakes::Owned;
use logweaver_marks::{ArgKind, Filter, Level, MarkKind, TEXT_MAX, set_filter};

use crate::{arg, callsite, drained, install, with_message};

#[test]
fn a_static_message_is_the_callsite_and_no_record_carries_it() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    for _ in 0..3 {
        log::warn!("disk {{almost}} full");
    }
    let sink = drained();
    let marks = with_message(&sink, "disk {{almost}} full");
    assert_eq!(marks.len(), 3, "each call a record of one callsite: {:?}", sink.marks);
    let mark = marks.first().unwrap();
    let site = callsite(mark);
    assert_eq!(site.kind(), MarkKind::Instant, "an instant");
    assert_eq!(site.name(), "disk {almost} full", "named by its message");
    assert_eq!(site.level(), Level::Warn, "its level");
    assert_eq!(site.target(), module_path!(), "its target");
    assert_eq!(site.file(), file!(), "its file");
    assert!(site.fields().is_empty(), "no message field");
    assert!(mark.args.is_empty(), "no argument");
    assert_eq!(mark.start, mark.end, "no duration");
}

/// Three calls on the line of the macro's own call: two static messages and a formatted one.
macro_rules! three_on_a_line {
    ($n:expr) => {{
        log::info!("opened");
        log::info!("closed {{early}}");
        log::info!("read {} bytes", $n);
    }};
}

#[test]
fn messages_of_one_line_are_each_kept() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    for n in 0..2_u64 {
        three_on_a_line!(n);
    }
    let sink = drained();
    let sites: Vec<_> = sink.marks.iter().map(callsite).collect();
    let line = sites.first().unwrap().line();
    assert!(sites.iter().all(|site| site.line() == line), "one line: {sites:?}");
    let messages: Vec<_> = sites.iter().map(|site| site.message()).collect();
    let round = ["opened", "closed {{early}}", "{message}"];
    assert_eq!(messages, [round, round].concat(), "each call its own message");
    let mut ids: Vec<_> = sink.marks.iter().map(|m| m.callsite.get()).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 3, "a callsite per message, found again: {ids:?}");
    let last = arg(sink.marks.last().unwrap(), "message");
    assert_eq!(last, Some(&Owned::Str("read 1 bytes".to_owned())), "the formatted text");
}

#[test]
fn a_formatted_message_is_the_first_field() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    for n in 0..2_u64 {
        log::info!("read {n} bytes");
    }
    let sink = drained();
    let marks = with_message(&sink, "{message}");
    assert_eq!(marks.len(), 2, "one callsite: {:?}", sink.marks);
    let site = callsite(marks.first().unwrap());
    assert_eq!(site.name(), "log", "a formatted message's callsite");
    let texts: Vec<_> = marks.iter().map(|m| arg(m, "message")).collect();
    let want = [
        Owned::Str("read 0 bytes".to_owned()),
        Owned::Str("read 1 bytes".to_owned()),
    ];
    assert_eq!(texts, want.iter().map(Some).collect::<Vec<_>>(), "formatted");
}

#[test]
fn key_values_are_fields_of_their_kinds() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let path = std::path::Path::new("/a/b");
    log::info!(n = 7_u64, d = -2_i64, x = 1.5_f64, ok = true, who = "me", c = 'é', path:?; "done");
    let sink = drained();
    let mark = with_message(&sink, "done").into_iter().next().unwrap();
    let names: Vec<_> = callsite(mark).fields().iter().map(|f| (f.name, f.kind)).collect();
    let any = ArgKind::Any;
    let want = [
        ("n", any),
        ("d", any),
        ("x", any),
        ("ok", any),
        ("who", any),
        ("c", any),
        ("path", any),
    ];
    assert_eq!(names, want, "a field per key, in order");
    assert_eq!(arg(mark, "n"), Some(&Owned::U64(7)));
    assert_eq!(arg(mark, "d"), Some(&Owned::I64(-2)));
    assert_eq!(arg(mark, "x"), Some(&Owned::F64(1.5)));
    assert_eq!(arg(mark, "ok"), Some(&Owned::Bool(true)));
    assert_eq!(arg(mark, "who"), Some(&Owned::Str("me".to_owned())));
    assert_eq!(arg(mark, "c"), Some(&Owned::Str("é".to_owned())));
    assert_eq!(
        arg(mark, "path"),
        Some(&Owned::Str("\"/a/b\"".to_owned())),
        "formatted with Debug"
    );
}

#[test]
fn a_key_its_callsite_lacks_is_lost_and_counted() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let target = "by_hand";
    let file = Some("by_hand.rs");
    let record = |kvs: &[(&str, u64)]| {
        let kvs: Vec<(&str, log::kv::Value<'_>)> = kvs.iter().map(|(k, v)| (*k, log::kv::Value::from(*v))).collect();
        log::logger().log(
            &log::Record::builder()
                .args(format_args!("by hand"))
                .level(log::Level::Info)
                .target(target)
                .file_static(file)
                .line(Some(1))
                .key_values(&kvs.as_slice())
                .build(),
        );
    };
    record(&[("a", 1), ("b", 2)]);
    record(&[("b", 3), ("c", 4)]);
    let sink = drained();
    let marks = with_message(&sink, "by hand");
    assert_eq!(marks.len(), 2, "one callsite: {:?}", sink.marks);
    let second = marks.last().unwrap();
    assert_eq!(arg(second, "b"), Some(&Owned::U64(3)), "found by name, out of place");
    assert_eq!(arg(second, "a"), None);
    assert_eq!(logweaver_log::counts().fields_lost.get(), 1, "c is lost");
}

#[test]
fn a_record_without_a_static_file_finds_its_callsite_by_content() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    for _ in 0..2 {
        // Made anew each time: the same text at another address.
        let file = String::from("gen_0.rs");
        let target = String::from("gen::0");
        log::logger().log(
            &log::Record::builder()
                .args(format_args!("made"))
                .level(log::Level::Info)
                .target(&target)
                .file(Some(&file))
                .line(Some(3))
                .build(),
        );
    }
    let sink = drained();
    let marks = with_message(&sink, "made");
    assert_eq!(marks.len(), 2, "both recorded: {:?}", sink.marks);
    assert_eq!(
        marks.first().unwrap().callsite,
        marks.last().unwrap().callsite,
        "one callsite"
    );
    let site = callsite(marks.first().unwrap());
    assert_eq!(
        (site.target(), site.file(), site.line()),
        ("gen::0", "gen_0.rs", 3),
        "its place, kept"
    );
}

#[test]
fn messages_of_one_line_without_a_static_file_are_each_kept() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let record = |args: std::fmt::Arguments<'_>| {
        let file = String::from("gen_0.rs");
        log::logger().log(
            &log::Record::builder()
                .args(args)
                .level(log::Level::Info)
                .target("gen")
                .file(Some(&file))
                .line(Some(3))
                .build(),
        );
    };
    for _ in 0..2 {
        record(format_args!("made"));
        record(format_args!("sold"));
    }
    let sink = drained();
    for message in ["made", "sold"] {
        let marks = with_message(&sink, message);
        assert_eq!(marks.len(), 2, "{message}: {:?}", sink.marks);
        let ids: Vec<_> = marks.iter().map(|m| m.callsite).collect();
        assert_eq!(ids.first(), ids.last(), "{message}: one callsite");
    }
}

#[test]
fn a_long_message_is_cut_and_counted() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let long = "é".repeat(100);
    log::info!("{long}");
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    let text = match arg(mark, "message") {
        Some(Owned::Str(text)) => text.as_str(),
        _ => "",
    };
    let max = usize::from(TEXT_MAX.get());
    assert!(
        text.len() <= max && text.len() > max - 2,
        "cut at {max} bytes: {}",
        text.len()
    );
    assert!(long.starts_with(text), "on a character boundary");
    assert_eq!(logweaver_log::counts().text_cut.get(), 1, "counted");
}

#[test]
fn a_long_info_message_is_whole_when_the_logger_is_told_to() {
    static LONG: MarksLogger = MarksLogger::new().long_records(Level::Info);
    log::set_logger(&LONG).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    set_filter(Filter::up_to(Level::Trace));
    let long = "é".repeat(2000);
    log::info!("{long}");
    log::debug!("{long}");
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    assert_eq!(arg(mark, "message"), Some(&Owned::Str(long)), "4000 bytes, none cut");
    assert_eq!(logweaver_log::counts().text_cut.get(), 1, "the debug record is cut");
}

#[test]
fn a_long_error_message_is_whole() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    let long = "é".repeat(2000);
    log::error!("{long}");
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    assert_eq!(arg(mark, "message"), Some(&Owned::Str(long)), "4000 bytes, none cut");
    assert_eq!(logweaver_log::counts().text_cut.get(), 0, "no cut counted");
}

#[test]
fn a_record_nests_in_the_span_of_its_thread() {
    install();
    set_filter(Filter::up_to(Level::Trace));
    {
        let _span = logweaver_marks::span!("outer");
        log::info!("inside");
    }
    log::info!("outside");
    let sink = drained();
    let depth = |m: &str| with_message(&sink, m).first().unwrap().depth;
    assert_eq!((depth("inside"), depth("outside")), (1, 0), "depth from the open span");
}
