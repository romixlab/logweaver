//! Callsite definitions, records and levels written and read back, borrowed and owned.

use exact_units::{Bytes, Count, Nanos, Seq};
use logweaver_core::{
    ArgKind, AsyncEnd, AsyncMarkItem, AsyncMarkItemOwned, BoostChange, BoostChangeOwned, BoostEnd, CallsiteDef,
    CallsiteDefOwned, CallsiteId, FieldDef, FilterChange, FilterChangeOwned, FilterOrigin, Level, Loss, MarkId,
    MarkItem, MarkItemOwned, MarkKind, OpenSpanItem, OpenSpanItemOwned, Privacy, Record, RecordOwned, SpanId,
    SpanTrace, ThreadId, Tick, TraceFlags, TraceId, Value, ValueKind,
};
use shrink_wrap::prelude::*;

const TRACE: SpanTrace = SpanTrace {
    trace_id: TraceId([0x4b; 16]),
    parent: Some(SpanId([0x0f; 8])),
    flags: TraceFlags::SAMPLED,
};

const FIELDS: [FieldDef<'static>; 2] = [
    FieldDef {
        name: "piece",
        kind: ArgKind::U64,
        privacy: Privacy::Unmarked,
    },
    FieldDef {
        name: "detail",
        kind: ArgKind::Any,
        privacy: Privacy::Private,
    },
];

#[expect(clippy::unwrap_used, reason = "a test fixture: a wrong one fails the test")]
fn definition() -> CallsiteDef<'static> {
    CallsiteDef {
        id: CallsiteId::new(3).unwrap(),
        name: "store.read",
        kind: MarkKind::Span,
        level: Level::Debug,
        target: "app::store",
        file: "src/store.rs",
        line: 42,
        message: "read piece {piece}",
        fields: MaxLen::new(RefVec::Slice { slice: &FIELDS }).unwrap(),
    }
}

#[expect(clippy::unwrap_used, reason = "a test fixture: a wrong one fails the test")]
fn mark(thread: u32, seq: u64) -> MarkId {
    MarkId {
        thread: ThreadId::new(thread).unwrap(),
        seq: Seq::new(seq),
    }
}

/// A field as wire revision w1.5 wrote it, without its privacy.
#[derive_shrink_wrap(derive(Clone, Debug), derive_borrowed(Copy))]
struct FieldBefore<'i> {
    name: &'i str,
    kind: ArgKind,
}

#[test]
fn a_field_saved_before_the_privacy_mark_reads_as_unmarked() {
    let before = FieldBefore {
        name: "piece",
        kind: ArgKind::U64,
    };
    let mut buf = [0_u8; 32];
    let bytes = before.to_ww_bytes(&mut buf).unwrap();
    let field = FieldDef::from_ww_bytes(bytes).unwrap();
    assert_eq!(
        (field.name, field.kind, field.privacy),
        ("piece", ArgKind::U64, Privacy::Unmarked),
        "the fields it has, and the default"
    );
}

#[test]
fn definition_round_trips() {
    let def = definition();
    let mut buf = [0_u8; 256];
    let bytes = def.to_ww_bytes(&mut buf).unwrap();
    assert_eq!(CallsiteDef::from_ww_bytes(bytes).unwrap(), def, "borrowed");

    let owned = CallsiteDefOwned::from_ww_bytes_owned(bytes).unwrap();
    assert_eq!(owned.name, "store.read", "the name");
    assert_eq!(owned.level, Level::Debug, "the level");
    let names: Vec<&str> = owned.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["piece", "detail"], "the fields in order");
    assert_eq!(
        owned.to_ww_bytes_owned().unwrap(),
        bytes,
        "the owned form writes the same bytes"
    );
}

#[test]
fn record_round_trips_with_its_arguments() {
    let mut args = Vec::new();
    args.push(ValueKind::U64.tag(0).unwrap());
    args.extend_from_slice(&7_u64.to_le_bytes());
    args.extend_from_slice(&[ValueKind::Str.tag(1).unwrap(), 2, b'o', b'k']);
    let record = Record {
        callsite: CallsiteId::new(3).unwrap(),
        start: Tick(1_000),
        end: Tick(1_250),
        id: mark(1, 9),
        depth: 2,
        cause: Some(mark(4, 0)),
        args_lost: true,
        args: RefVec::new_bytes(&args),
        trace: Some(TRACE),
    };
    let mut buf = [0_u8; 256];
    let bytes = record.to_ww_bytes(&mut buf).unwrap();
    let read = Record::from_ww_bytes(bytes).unwrap();
    assert_eq!(read, record, "borrowed");
    let values: Vec<Value<'_>> = read.args().map(|a| a.unwrap().value).collect();
    assert_eq!(values, [Value::U64(7), Value::Str("ok")], "the arguments");

    let owned = RecordOwned::from_ww_bytes_owned(bytes).unwrap();
    assert_eq!(owned.cause, Some(mark(4, 0)), "the cause");
    assert_eq!(owned.trace, Some(TRACE), "the trace");
    assert_eq!(owned.args().count(), 2, "the owned form splits the same arguments");
    assert_eq!(
        owned.to_ww_bytes_owned().unwrap(),
        bytes,
        "the owned form writes the same bytes"
    );
}

#[test]
fn record_without_cause_or_arguments() {
    let record = Record {
        callsite: CallsiteId::new(1).unwrap(),
        start: Tick(5),
        end: Tick(5),
        id: mark(1, 0),
        depth: 0,
        cause: None,
        args_lost: false,
        args: RefVec::new_bytes(&[]),
        trace: None,
    };
    let mut buf = [0_u8; 64];
    let bytes = record.to_ww_bytes(&mut buf).unwrap();
    let read = Record::from_ww_bytes(bytes).unwrap();
    assert_eq!(read, record, "read back");
    assert_eq!(read.args().count(), 0, "no arguments");
}

#[test]
fn level_is_saved_in_three_bits_from_error() {
    for (level, code) in Level::ALL.into_iter().zip(0_u8..) {
        let mut buf = [0_u8; 4];
        let bytes = level.to_ww_bytes(&mut buf).unwrap();
        assert_eq!(bytes, [code << 5], "{level} is {code} in the top 3 bits");
        assert_eq!(Level::from_ww_bytes(bytes).unwrap(), level, "{level} reads back");
    }
    assert!(Level::from_ww_bytes(&[5 << 5]).is_err(), "no level past trace");
}

#[test]
fn zero_ids_are_refused() {
    assert_eq!(CallsiteId::new(0), None, "no callsite is 0");
    assert_eq!(ThreadId::new(0), None, "no thread is 0");
    assert_eq!(
        CallsiteId::from_ww_bytes(&[0; 4]).err(),
        Some(ShrinkWrapError::SubtypeOutOfRange),
        "a saved callsite id of 0 is refused"
    );
    assert_eq!(
        ThreadId::from_ww_bytes(&[0; 4]).err(),
        Some(ShrinkWrapError::SubtypeOutOfRange),
        "a saved thread id of 0 is refused"
    );
}

#[test]
fn too_many_fields_are_refused() {
    let many = [FIELDS[0]; logweaver_core::FIELDS_MAX + 1];
    let fields: Result<MaxLen<RefVec<'_, FieldDef<'_>>, { logweaver_core::FIELDS_MAX }>, _> =
        MaxLen::new(RefVec::Slice { slice: &many });
    assert_eq!(fields.err(), Some(ShrinkWrapError::MaxLenExceeded), "past FIELDS_MAX");
}

#[test]
fn mark_item_round_trips_and_gives_its_record() {
    let mut args = Vec::new();
    args.push(ValueKind::U64.tag(0).unwrap());
    args.extend_from_slice(&7_u64.to_le_bytes());
    let item = MarkItem {
        callsite: CallsiteId::new(3).unwrap(),
        seq: Seq::new(9),
        cause: Some(mark(4, 0)),
        args_lost: true,
        args: RefVec::new_bytes(&args),
        trace: Some(TRACE),
    };
    let mut buf = [0_u8; 128];
    let bytes = item.to_ww_bytes(&mut buf).unwrap();
    let read = MarkItem::from_ww_bytes(bytes).unwrap();
    assert_eq!(read, item, "borrowed");
    let owned = MarkItemOwned::from_ww_bytes_owned(bytes).unwrap();
    assert_eq!(
        owned.to_ww_bytes_owned().unwrap(),
        bytes,
        "the owned form writes the same bytes"
    );

    let record = read.record(ThreadId::new(2).unwrap(), 1, (Tick(100), Tick(250)));
    assert_eq!(
        record.id,
        mark(2, 9),
        "the thread from the track, the number from the item"
    );
    assert_eq!(
        (record.start, record.end, record.depth),
        (Tick(100), Tick(250), 1),
        "ends and depth"
    );
    assert_eq!(record.cause, Some(mark(4, 0)), "the cause");
    assert_eq!(record.trace, Some(TRACE), "the trace");
    assert_eq!(record.args().count(), 1, "the arguments");
}

#[test]
fn mark_item_without_arguments_is_small() {
    let item = MarkItem {
        callsite: CallsiteId::new(3).unwrap(),
        seq: Seq::new(1_000_000),
        cause: None,
        args_lost: false,
        args: RefVec::new_bytes(&[]),
        trace: None,
    };
    let mut buf = [0_u8; 64];
    let bytes = item.to_ww_bytes(&mut buf).unwrap();
    assert!(bytes.len() <= 16, "{} bytes: {bytes:?}", bytes.len());
}

#[test]
fn losses_round_trip() {
    let losses = [
        Loss::Thread {
            thread: ThreadId::new(3).unwrap(),
            dropped: Count::new(12),
        },
        Loss::Marks {
            dropped: Count::new(12),
            args_lost: Count::new(1),
            unregistered: Count::new(0),
        },
        Loss::Writer { records: Count::new(5) },
        Loss::Target {
            target: "ww_tape::read",
            dropped: Count::new(40_000),
            bytes: Bytes::new(1_280_000),
        },
        Loss::Echo { lines: Count::new(9) },
        Loss::RoundTrips { trips: Count::new(2) },
    ];
    for loss in losses {
        let mut buf = [0_u8; 64];
        let bytes = loss.to_ww_bytes(&mut buf).unwrap();
        assert_eq!(Loss::from_ww_bytes(bytes).unwrap(), loss, "{loss:?} reads back");
    }
}

#[test]
fn filter_changes_round_trip() {
    for origin in [FilterOrigin::Call, FilterOrigin::Remote, FilterOrigin::Other] {
        let change = FilterChange {
            seq: Seq::new(2),
            filter: "info,store=trace",
            origin,
        };
        let mut buf = [0_u8; 64];
        let bytes = change.to_ww_bytes(&mut buf).unwrap();
        let back = FilterChangeOwned::from_ww_bytes_owned(bytes).unwrap();
        assert_eq!(
            (back.seq, back.filter.as_str(), back.origin),
            (change.seq, change.filter, origin),
            "{change:?} reads back"
        );
    }
}

#[test]
fn boost_changes_round_trip() {
    let changes = [
        BoostChange::Start {
            seq: Seq::new(1),
            filter: "ww_tape::read=trace",
            span: "",
            lasting: Nanos::new(30_000_000_000),
            origin: FilterOrigin::Remote,
        },
        BoostChange::Start {
            seq: Seq::new(2),
            filter: "store=debug",
            span: "request",
            lasting: Nanos::new(1),
            origin: FilterOrigin::Call,
        },
        BoostChange::End {
            seq: Seq::new(3),
            boost: Seq::new(1),
            why: BoostEnd::Lapsed,
        },
        BoostChange::End {
            seq: Seq::new(4),
            boost: Seq::new(2),
            why: BoostEnd::Ended {
                origin: FilterOrigin::Remote,
            },
        },
    ];
    for change in changes {
        let mut buf = [0_u8; 64];
        let bytes = change.to_ww_bytes(&mut buf).unwrap();
        assert_eq!(
            BoostChange::from_ww_bytes(bytes).unwrap(),
            change,
            "{change:?} reads back"
        );
        let owned = BoostChangeOwned::from_ww_bytes_owned(bytes).unwrap();
        assert_eq!(
            matches!(owned, BoostChangeOwned::Start { .. }),
            matches!(change, BoostChange::Start { .. }),
            "{change:?} reads back owned"
        );
    }
}

#[test]
fn async_spans_round_trip() {
    let item = || MarkItem {
        callsite: CallsiteId::new(3).unwrap(),
        seq: Seq::new(9),
        cause: Some(mark(4, 0)),
        args_lost: false,
        args: RefVec::new_bytes(&[1, 2, 3]),
        trace: None,
    };
    let thread = ThreadId::new(7).unwrap();
    for end in [AsyncEnd::Ended, AsyncEnd::Dropped, AsyncEnd::Open] {
        let span = AsyncMarkItem {
            thread,
            end,
            mark: item(),
        };
        let mut buf = [0_u8; 64];
        let bytes = span.to_ww_bytes(&mut buf).unwrap();
        assert_eq!(AsyncMarkItem::from_ww_bytes(bytes).unwrap(), span, "borrowed, {end:?}");
        let owned = AsyncMarkItemOwned::from_ww_bytes_owned(bytes).unwrap();
        assert_eq!(owned.mark.args, [1, 2, 3], "the arguments, {end:?}");
        assert_eq!(owned.to_ww_bytes_owned().unwrap(), bytes, "the same bytes, {end:?}");
    }

    let open = OpenSpanItem {
        start: Tick(1_000),
        thread,
        mark: item(),
    };
    let mut buf = [0_u8; 64];
    let bytes = open.to_ww_bytes(&mut buf).unwrap();
    assert_eq!(OpenSpanItem::from_ww_bytes(bytes).unwrap(), open, "open, borrowed");
    let owned = OpenSpanItemOwned::from_ww_bytes_owned(bytes).unwrap();
    assert_eq!(owned.start, Tick(1_000), "its start");
    assert_eq!(owned.to_ww_bytes_owned().unwrap(), bytes, "open, the same bytes");
}
