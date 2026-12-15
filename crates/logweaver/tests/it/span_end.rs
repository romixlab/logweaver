//! What a reader sees of a thread span whose fields were set at its end: the fields among the others of its record.

use logweaver::Settings;
use logweaver_core::{Arg, ArgKind, Args, Value};
use logweaver_marks::{Drain, Filter, Level, end_span, set_filter, span};

use crate::common::{finish, memory_writer, named};

#[test]
fn a_chunk_span_is_read_back_with_the_sums_set_at_its_end() {
    set_filter(Filter::up_to(Level::Trace));
    let mut writer = memory_writer(Settings::default());
    let chunk = span!("chunk", chunk: u64 = 3, decode_ns: u64 = _, outcome: str = _, frames: u64 = _);
    let decode = span!("chunk.decode");
    drop(decode);
    end_span!(chunk, decode_ns: u64 = 1_250_000, outcome = "sealed", frames: u64 = 48);
    Drain::new().drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());

    let read = finish(writer);
    let defs = read.callsites();
    let def = named(&defs, "chunk");
    let fields: Vec<(&str, ArgKind)> = def.fields.iter().map(|f| (f.name.as_str(), f.kind)).collect();
    assert_eq!(
        fields,
        [
            ("chunk", ArgKind::U64),
            ("decode_ns", ArgKind::U64),
            ("outcome", ArgKind::Str),
            ("frames", ArgKind::U64)
        ],
        "the definition names the fields set at the end"
    );
    let lanes = read.lanes();
    let top = lanes.iter().find(|l| l.depth == 0).unwrap();
    let (start, end, item) = top.items.iter().find(|(_, _, m)| m.callsite == def.id).unwrap();
    assert!(start < end, "a span with a duration");
    let args: Vec<Arg<'_>> = Args::new(&item.args).map(Result::unwrap).collect();
    let want = [
        Arg {
            field: 0,
            value: Value::U64(3),
        },
        Arg {
            field: 1,
            value: Value::U64(1_250_000),
        },
        Arg {
            field: 2,
            value: Value::Str("sealed"),
        },
        Arg {
            field: 3,
            value: Value::U64(48),
        },
    ];
    assert_eq!(args, want, "each value at its field's index");
    assert!(!item.args_lost, "none lost");
    let nested = lanes.iter().find(|l| l.depth == 1).unwrap();
    assert_eq!(
        nested.items.first().unwrap().2.callsite,
        named(&defs, "chunk.decode").id,
        "its part nests in it"
    );
}
