//! The logging macros: the callsites they declare and the marks they record, as a drain hands them on.

use std::cell::Cell;

use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{
    ArgKind, Callsite, Drain, FieldValue, Filter, Level, MarkKind, Marker, debug, error, event, info, kind, set_filter,
    span, trace, warn,
};

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The callsite of `mark`, as the drain handed it.
fn callsite_of(sink: &Collect, mark: &Kept) -> Option<&'static Callsite> {
    let found = sink.callsites.iter().find(|(id, _)| *id == mark.callsite);
    found.map(|(_, callsite)| *callsite)
}

/// Each field's name and kind.
fn fields(callsite: &Callsite) -> Vec<(&'static str, ArgKind)> {
    callsite.fields().iter().map(|f| (f.name, f.kind)).collect()
}

#[test]
fn a_log_macro_declares_its_callsite_in_place() {
    set_filter(Filter::up_to(Level::Trace));
    let piece = 7_u32;
    let line = line!() + 1;
    info!("read {bytes} bytes of {piece}", bytes: u64 = 4096_u64, lane = "3");
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    let callsite = callsite_of(&sink, mark).unwrap();
    assert_eq!(callsite.name(), "read {bytes} bytes of {piece}", "named by its message");
    assert_eq!(
        callsite.message(),
        "read {bytes} bytes of {piece}",
        "the message as written"
    );
    assert_eq!(callsite.kind(), MarkKind::Instant, "a log line is an instant");
    assert_eq!(callsite.level(), Level::Info, "at the macro's level");
    assert_eq!(callsite.target(), module_path!(), "in the caller's module");
    assert_eq!(callsite.file(), file!(), "in the caller's file");
    assert_eq!(callsite.line(), line, "at the call's line");
    let want = [("bytes", ArgKind::U64), ("lane", ArgKind::Any), ("piece", ArgKind::Any)];
    assert_eq!(
        fields(callsite),
        want,
        "the call's fields, then the placeholders it does not list"
    );
    let args = [
        (0, Owned::U64(4096)),
        (1, Owned::Str("3".to_owned())),
        (2, Owned::U64(7)),
    ];
    assert_eq!(mark.args, args, "each value by its field's index");
    assert_eq!(mark.start, mark.end, "an instant has no duration");
}

#[test]
fn a_log_macro_takes_a_name() {
    set_filter(Filter::up_to(Level::Trace));
    warn!(name: "store.retry", "retry {attempt}", attempt = 2_u8);
    let sink = drained();
    let callsite = callsite_of(&sink, sink.marks.first().unwrap()).unwrap();
    assert_eq!(callsite.name(), "store.retry", "the name given");
    assert_eq!(callsite.message(), "retry {attempt}", "the message kept");
    assert_eq!(callsite.level(), Level::Warn, "at warn");
}

#[test]
fn each_log_macro_has_its_level() {
    set_filter(Filter::up_to(Level::Trace));
    error!("e");
    warn!("w");
    info!("i");
    debug!("d");
    trace!("t");
    let sink = drained();
    let got: Vec<(&str, Level)> = sink
        .marks
        .iter()
        .map(|m| callsite_of(&sink, m).unwrap())
        .map(|c| (c.name(), c.level()))
        .collect();
    let want = [
        ("e", Level::Error),
        ("w", Level::Warn),
        ("i", Level::Info),
        ("d", Level::Debug),
        ("t", Level::Trace),
    ];
    assert_eq!(got, want, "error! to trace!");
}

#[test]
fn a_span_macro_times_its_scope() {
    set_filter(Filter::up_to(Level::Trace));
    let piece = 7_u64;
    {
        let read = span!(Level::Debug, "store.read", "read {piece}", bytes: u64 = 4096_u32);
        assert!(read.is_on(), "a span macro gives the guard");
        event!("store.hit");
    }
    let sink = drained();
    let [hit, read] = <&[Kept; 2]>::try_from(sink.marks.as_slice()).unwrap();
    let callsite = callsite_of(&sink, read).unwrap();
    assert_eq!(callsite.name(), "store.read", "the span's name");
    assert_eq!(callsite.kind(), MarkKind::Span, "a span");
    assert_eq!(callsite.level(), Level::Debug, "at the level given");
    assert_eq!(callsite.message(), "read {piece}", "with its message");
    let want = [("bytes", ArgKind::U64), ("piece", ArgKind::Any)];
    assert_eq!(fields(callsite), want, "its fields");
    assert_eq!(
        read.args,
        [(0, Owned::U64(4096)), (1, Owned::U64(7))],
        "set at the start"
    );
    assert_eq!(hit.depth, 1, "a mark inside the span nests in it");
    assert!(read.start <= hit.start, "the span starts first");
    assert!(hit.end <= read.end, "and ends last");
    let hit = callsite_of(&sink, hit).unwrap();
    assert_eq!(hit.kind(), MarkKind::Instant, "event! marks an instant");
    assert_eq!(hit.level(), Level::Info, "at info without a level");
}

#[test]
fn off_evaluates_no_value() {
    set_filter(Filter::up_to(Level::Info));
    let evaluated = Cell::new(0_u32);
    let value = || {
        evaluated.set(evaluated.get() + 1);
        1_u64
    };
    debug!("off at info", n = value());
    drop(span!(Level::Trace, "off.span", n = value()));
    set_filter(Filter::OFF);
    error!("off", n = value());
    event!("off.event", n = value());
    let sink = drained();
    assert!(sink.marks.is_empty(), "nothing recorded: {:?}", sink.marks);
    assert_eq!(evaluated.get(), 0, "no value evaluated");
}

#[test]
fn every_kind_of_value_keeps_its_tag() {
    set_filter(Filter::up_to(Level::Trace));
    let text = "t";
    let owned = String::from("o");
    let raw = vec![1_u8, 2];
    let (a, b) = (2_u64, 3_u64);
    event!(
        "kinds",
        small = 1_u8,
        wide = 2_usize,
        negative = -3_i32,
        pointer = -4_isize,
        float = 0.5_f32,
        flag = true,
        text,
        owned,
        borrowed = &&text,
        raw,
        array = [9_u8; 2],
        less = a < b,
    );
    let sink = drained();
    let want = [
        (0, Owned::U64(1)),
        (1, Owned::U64(2)),
        (2, Owned::I64(-3)),
        (3, Owned::I64(-4)),
        (4, Owned::F64(0.5)),
        (5, Owned::Bool(true)),
        (6, Owned::Str("t".to_owned())),
        (7, Owned::Str("o".to_owned())),
        (8, Owned::Str("t".to_owned())),
        (9, Owned::Bytes(vec![1, 2])),
        (10, Owned::Bytes(vec![9, 9])),
        (11, Owned::Bool(true)),
    ];
    assert_eq!(sink.marks.first().unwrap().args, want, "each value with its own kind");
    assert_eq!(owned, "o", "a field borrows its value");
}

#[test]
fn every_declared_kind_takes_its_values() {
    set_filter(Filter::up_to(Level::Trace));
    let raw = [1_u8, 2];
    event!(
        "declared",
        u: u64 = 1_u16,
        i: i64 = -2_i8,
        f: f64 = 1.5_f64,
        b: bool = false,
        s: str = String::from("s"),
        raw: bytes,
    );
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    let want = [
        ("u", ArgKind::U64),
        ("i", ArgKind::I64),
        ("f", ArgKind::F64),
        ("b", ArgKind::Bool),
        ("s", ArgKind::Str),
        ("raw", ArgKind::Bytes),
    ];
    assert_eq!(fields(callsite_of(&sink, mark).unwrap()), want, "the kinds declared");
    let args = [
        (0, Owned::U64(1)),
        (1, Owned::I64(-2)),
        (2, Owned::F64(1.5)),
        (3, Owned::Bool(false)),
        (4, Owned::Str("s".to_owned())),
        (5, Owned::Bytes(vec![1, 2])),
    ];
    assert_eq!(mark.args, args, "the values as their kinds");
}

/// An application's own type, which fits a `u64` field.
struct Piece(u32);

impl FieldValue<kind::U64> for Piece {
    fn set(&self, marker: &mut Marker, field: u8) {
        marker.u64(field, u64::from(self.0));
    }
}

#[test]
fn an_application_type_fits_the_kinds_it_implements() {
    set_filter(Filter::up_to(Level::Trace));
    let piece = Piece(5);
    info!("piece {piece}", piece: u64);
    let sink = drained();
    assert_eq!(
        sink.marks.first().unwrap().args,
        [(0, Owned::U64(5))],
        "written as a u64"
    );
}

#[test]
fn a_call_takes_fields_max_fields() {
    set_filter(Filter::up_to(Level::Trace));
    event!(
        "many",
        f0 = false,
        f1 = true,
        f2 = false,
        f3 = true,
        f4 = false,
        f5 = true,
        f6 = false,
        f7 = true,
        f8 = false,
        f9 = true,
        f10 = false,
        f11 = true,
        f12 = false,
        f13 = true,
        f14 = false,
        f15 = true,
        f16 = false,
        f17 = true,
        f18 = false,
        f19 = true,
        f20 = false,
        f21 = true,
        f22 = false,
        f23 = true,
        f24 = false,
        f25 = true,
        f26 = false,
        f27 = true,
        f28 = false,
        f29 = true,
        f30 = false,
        f31 = true
    );
    let sink = drained();
    let mark = sink.marks.first().unwrap();
    assert_eq!(
        callsite_of(&sink, mark).unwrap().fields().len(),
        usize::from(logweaver_marks::FIELDS_MAX),
        "FIELDS_MAX fields declared"
    );
    let last = mark.args.last().unwrap();
    assert_eq!(last, &(31, Owned::Bool(true)), "the last one recorded");
}

#[test]
fn an_unsuffixed_number_takes_its_declared_kind() {
    set_filter(Filter::up_to(Level::Trace));
    event!("literals", u: u64 = 4096, i: i64 = 5, f: f64 = 2, g: f64 = 0.25, any = 7);
    let sink = drained();
    let want = [
        (0, Owned::U64(4096)),
        (1, Owned::I64(5)),
        (2, Owned::F64(2.0)),
        (3, Owned::F64(0.25)),
        (4, Owned::I64(7)),
    ];
    assert_eq!(
        sink.marks.first().unwrap().args,
        want,
        "typed by the field, an i32 without one"
    );
}
