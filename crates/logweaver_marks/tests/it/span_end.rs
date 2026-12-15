//! Thread spans whose fields are set at their end: by `end_span!`, while open by `Marker::field`, or left unset.

use std::cell::Cell;

use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{ArgKind, Drain, Filter, Level, counts, end_span, event, kind, set_filter, span};
use logweaver_testkit::alloc::allocations;

fn on() {
    set_filter(Filter::up_to(Level::Trace));
}

fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The marks of `sink` of the callsite named `name`.
fn named<'a>(sink: &'a Collect, name: &str) -> Vec<&'a Kept> {
    let ids: Vec<_> = sink
        .callsites
        .iter()
        .filter(|(_, callsite)| callsite.name() == name)
        .map(|(id, _)| *id)
        .collect();
    sink.marks.iter().filter(|m| ids.contains(&m.callsite)).collect()
}

/// The only mark of `sink` named `name`.
#[expect(clippy::unwrap_used, reason = "a test helper: a missing mark fails the test")]
fn one<'a>(sink: &'a Collect, name: &str) -> &'a Kept {
    let marks = named(sink, name);
    assert_eq!(marks.len(), 1, "one {name}: {:?}", sink.marks);
    marks.first().copied().unwrap()
}

#[test]
fn a_thread_span_ends_with_the_sums_of_its_parts() {
    on();
    let chunk = span!("chunk", chunk: u64 = 3, decode_ns: u64 = _, infer_ns: u64 = _, frames: u64 = _);
    let mut decode_ns = 0_u64;
    let mut infer_ns = 0_u64;
    for batch in 1..=4_u64 {
        let decode = span!("chunk.decode", batch);
        decode_ns = decode_ns.saturating_add(100);
        drop(decode);
        infer_ns = infer_ns.saturating_add(batch.saturating_mul(10));
    }
    end_span!(chunk, decode_ns, infer_ns, frames: u64 = 48);
    let sink = drained();
    let chunk = one(&sink, "chunk");
    assert_eq!(chunk.async_end, None, "a span of its thread");
    assert_eq!(chunk.depth, 0, "at the depth it opened at");
    assert_eq!(
        chunk.args,
        [
            (0, Owned::U64(3)),
            (1, Owned::U64(400)),
            (2, Owned::U64(100)),
            (3, Owned::U64(48))
        ],
        "the field of the start, then those of the end at their places"
    );
    let decodes = named(&sink, "chunk.decode");
    assert_eq!(decodes.len(), 4, "its parts");
    assert!(
        decodes
            .iter()
            .all(|d| d.depth == 1 && chunk.start <= d.start && d.end <= chunk.end),
        "nested in it"
    );
    assert!(sink.marks.iter().all(|m| !m.args_lost), "no argument lost");
}

#[test]
fn a_field_set_while_open_is_recorded_when_the_guard_drops() {
    on();
    let mut read = span!("store.read", piece: u64 = 7, bytes: u64 = _, ok: bool = _);
    read.field::<kind::U64, _>("bytes", &4096_u64);
    drop(read);
    let sink = drained();
    let read = one(&sink, "store.read");
    assert_eq!(
        read.args,
        [(0, Owned::U64(7)), (1, Owned::U64(4096))],
        "the field set while open; the one never set is absent"
    );
    let callsite = sink.callsites.iter().find(|(id, _)| *id == read.callsite).unwrap().1;
    let declared: Vec<_> = callsite.fields().iter().map(|f| (f.name, f.kind)).collect();
    assert_eq!(
        declared,
        [("piece", ArgKind::U64), ("bytes", ArgKind::U64), ("ok", ArgKind::Bool)],
        "every field declared at the start, `_` ones too"
    );
}

#[test]
fn an_end_field_is_typed_by_its_declared_kind_or_its_value() {
    on();
    let call = span!("call", outcome: str = _, took = _);
    end_span!(call, outcome = "done", took = -2_i64);
    let sink = drained();
    assert_eq!(
        one(&sink, "call").args,
        [(0, Owned::Str("done".to_owned())), (1, Owned::I64(-2))],
        "a str and a value of any kind"
    );
}

#[test]
fn a_span_that_is_off_computes_no_end_field() {
    set_filter(Filter::OFF);
    let computed = Cell::new(0_u32);
    let value = || {
        computed.set(computed.get().saturating_add(1));
        7_u64
    };
    let chunk = span!("chunk", frames: u64 = _, decode_ns: u64 = _);
    end_span!(chunk, frames = value(), decode_ns = value());
    assert_eq!(computed.get(), 0, "no value computed");
    on();
    assert!(drained().marks.is_empty(), "nothing recorded");
}

#[test]
fn an_unknown_name_is_counted_as_a_lost_argument_in_a_release_build() {
    if cfg!(debug_assertions) {
        return;
    }
    on();
    let before = counts().args_lost;
    let chunk = span!("chunk", frames: u64 = _);
    end_span!(chunk, frame: u64 = 3);
    assert_eq!(
        counts().args_lost.get(),
        before.get().saturating_add(1),
        "one argument lost"
    );
    let sink = drained();
    assert!(one(&sink, "chunk").args_lost, "and the mark says so");
}

#[test]
fn warm_spans_with_end_fields_allocate_nothing() {
    on();
    let chunk = |n: u64| {
        let chunk = span!("chunk", n, decode_ns: u64 = _);
        end_span!(chunk, decode_ns: u64 = n.saturating_mul(3));
    };
    chunk(0);
    let before = allocations();
    (1..=100).for_each(chunk);
    assert_eq!(allocations(), before, "100 warm spans allocated nothing");
    event!("test.after");
}

#[cfg(debug_assertions)]
mod refused {
    use super::{end_span, on, span};

    #[test]
    #[should_panic(expected = "span chunk declares no field `frame`")]
    fn a_field_the_span_does_not_declare() {
        on();
        end_span!(span!("chunk", frames: u64 = _), frame = 3_u64);
    }

    #[test]
    #[should_panic(expected = "field `frames` of span chunk is declared U64")]
    fn a_value_of_another_kind() {
        on();
        end_span!(span!("chunk", frames: u64 = _), frames = 3);
    }
}
