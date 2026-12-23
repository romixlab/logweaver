//! What a call declares of who may see its fields' values, and the values of secret ones.

use logweaver_marks::fakes::{Collect, Owned};
use logweaver_marks::{
    ArgKind, Callsite, CallsiteId, Drain, Field, Filter, Level, Privacy, Records, Sink, ThreadInfo, async_span,
    async_span_with, end_span, info, instant, kind, open_spans, set_filter, span,
};

#[cfg(test)]
fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

#[test]
fn a_field_carries_the_mark_after_its_kind() {
    set_filter(Filter::up_to(Level::Trace));
    let path = "/srv/a";
    info!("read {path}", count: u64 plain = 3, label: str private = path, key: bytes secret = &[7_u8][..], path: str plain, ratio = 0.5);
    let sink = drained();
    let (_, callsite) = sink.callsites.first().unwrap();
    let declared: Vec<_> = callsite.fields().iter().map(|f| (f.name, f.kind, f.privacy)).collect();
    assert_eq!(
        declared,
        [
            ("count", ArgKind::U64, Privacy::Plain),
            ("label", ArgKind::Str, Privacy::Private),
            ("key", ArgKind::Bytes, Privacy::Secret),
            ("path", ArgKind::Str, Privacy::Plain),
            ("ratio", ArgKind::Any, Privacy::Unmarked),
        ]
    );
}

#[test]
fn a_secret_value_is_evaluated_and_never_in_the_mark() {
    set_filter(Filter::up_to(Level::Trace));
    let mut asked = 0_u8;
    let mut token = || {
        asked = asked.saturating_add(1);
        "hunter2"
    };
    info!("sign in", token: str secret = token(), try_number: u64 = 1);
    drop(span!("sign_in", token: str secret = token()));
    drop(async_span!("sign_in", token: str secret = token()));
    assert_eq!(asked, 3, "evaluated once by each call");
    let sink = drained();
    let args: Vec<_> = sink.marks.iter().map(|m| (m.args.clone(), m.args_lost)).collect();
    assert_eq!(
        args,
        [(vec![(1, Owned::U64(1))], false), (vec![], false), (vec![], false)],
        "left out, and not counted as lost"
    );
}

#[test]
fn a_secret_field_may_be_left_for_the_end() {
    set_filter(Filter::up_to(Level::Trace));
    let call = span!("call", token: str secret = _, frames: u64 = _);
    end_span!(call, frames: u64 = 2);
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    assert_eq!(mark.args, [(1, Owned::U64(2))]);
}

#[test]
fn a_secret_value_set_by_name_is_never_in_the_mark() {
    set_filter(Filter::up_to(Level::Trace));
    let call = span!("call", token: str secret = _, frames: u64 = _);
    end_span!(call, token: str = "hunter2", frames: u64 = 2);
    let call = async_span!("call", token: bytes secret = _, frames: u64 = _);
    end_span!(call, token: bytes = b"hunter2", frames: u64 = 2);
    let mut call = span!("call", token = _, pin: u64 secret = _);
    call.field::<kind::U64, _>("pin", &4417_u64);
    drop(call);
    let mut call = async_span!("call", token: str secret = _);
    call.field::<kind::Str, _>("token", "hunter2");
    call.end();
    let sink = drained();
    let args: Vec<_> = sink.marks.iter().map(|m| (m.args.clone(), m.args_lost)).collect();
    let frames = (vec![(1, Owned::U64(2))], false);
    assert_eq!(
        args,
        [frames.clone(), frames, (vec![], false), (vec![], false)],
        "left out, and not counted as lost"
    );
}

/// What `{:?}` gives of the records and marks a drain hands on.
#[derive(Default)]
struct Printed(Vec<String>);

impl Sink for Printed {
    fn callsite(&mut self, _id: CallsiteId, _callsite: &'static Callsite) {}

    fn records(&mut self, _thread: ThreadInfo<'_>, records: Records<'_>) {
        self.0.push(format!("{records:?}"));
        self.0.extend(records.map(|mark| format!("{mark:?}")));
    }

    fn gauge(&mut self, _at: exact_units::Nanos<u64>, _name: &'static str, _value: i64) {}
}

#[test]
fn debug_output_holds_no_value_set_by_index() {
    static CALL: Callsite =
        Callsite::span("call").with_fields(&[Field::new("token", ArgKind::Str).with_privacy(Privacy::Secret)]);
    static SIGN_IN: Callsite =
        Callsite::instant("sign_in").with_fields(&[Field::new("token", ArgKind::Str).with_privacy(Privacy::Secret)]);
    const TOKEN: &str = "hunter2";

    set_filter(Filter::up_to(Level::Trace));
    let mut drain = Drain::new();
    let mut printed = Printed::default();
    drain.drain(&mut printed);
    let mut mark = instant(&SIGN_IN);
    mark.str(0, TOKEN);
    let call = async_span_with(&CALL, |m| {
        m.str(0, TOKEN);
    });
    printed.0.push(format!("{mark:?}"));
    drop(mark);
    // The guard shows its thread's buffer and table, which now hold the instant's record and the span's listing
    printed.0.push(format!("{call:?}"));
    let mut listed = Vec::new();
    open_spans(&mut listed);
    assert_eq!(listed.len(), 1, "the open span is listed");
    printed.0.push(format!("{listed:?}"));
    drain.drain(&mut printed);
    call.end();
    drain.drain(&mut printed);

    assert_eq!(printed.0.len(), 7, "3 guards and lists, 2 drains of 1 record each");
    let bytes = format!("{:?}", TOKEN.as_bytes());
    let bytes = bytes.trim_matches(['[', ']']);
    for text in &printed.0 {
        assert!(!text.contains(TOKEN) && !text.contains(bytes), "{text}");
    }
}

#[test]
fn a_raw_identifier_declares_its_name_without_the_prefix() {
    set_filter(Filter::up_to(Level::Trace));
    let r#type = "lane";
    info!("a {type}", r#type: str plain);
    let call = span!("call", r#type: str = _);
    end_span!(call, r#type: str = "queue");
    let sink = drained();
    for (_, callsite) in &sink.callsites {
        let names: Vec<_> = callsite.fields().iter().map(|f| f.name).collect();
        assert_eq!(names, ["type"], "{}", callsite.name());
    }
    let args: Vec<_> = sink.marks.iter().map(|m| m.args.clone()).collect();
    assert_eq!(
        args,
        [[(0, Owned::Str("lane".into()))], [(0, Owned::Str("queue".into()))]]
    );
}
