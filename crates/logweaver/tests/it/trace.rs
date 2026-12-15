//! What a reader sees of trace ids: the trace a span names, each mark's span id and remote parent as relation
//! values, and the key that turns a span id back into its mark.

use eventfull_store::{Placed, Relations};
use logweaver::{Settings, tracks};
use logweaver_core::{AsyncMarkItemOwned, MarkId, SpanId, SpanIds, ThreadId};
use logweaver_marks::trace::{self, TraceContext, TraceFlags, TraceId};
use logweaver_marks::{Drain, Filter, Level, async_span, event, set_filter, span};
use shrink_wrap::prelude::*;

use crate::common::{Read, dimension, finish, memory_writer, named};

const REMOTE: TraceContext = TraceContext {
    trace_id: TraceId([0x4b; 16]),
    parent_id: SpanId([0x0f; 8]),
    flags: TraceFlags::SAMPLED,
};

/// The values of `track`'s relations [`tracks::TRACE_SPAN`] and [`tracks::TRACE_PARENT`], item by item.
fn trace_relations(read: &Read, track: eventfull_core::TrackId) -> Vec<(u64, u64)> {
    let relations = Relations::of_chain(&read.r, None, track).unwrap();
    let span = relations.relation(tracks::TRACE_SPAN).unwrap();
    let parent = relations.relation(tracks::TRACE_PARENT).unwrap();
    (0..read.items(track).len())
        .map(|o| {
            let item = relations.name(Placed::Run(o.try_into().unwrap())).unwrap();
            let value = |r| relations.value(&item, r).unwrap().unwrap();
            (value(span), value(parent))
        })
        .collect()
}

fn id_value(id: SpanId) -> u64 {
    u64::from_be_bytes(id.0)
}

#[test]
fn a_lane_holds_the_trace_and_the_ids_of_its_marks() {
    set_filter(Filter::up_to(Level::Trace));
    let mut writer = memory_writer(Settings::default());
    let mut drain = Drain::new();
    let mut request = span!("request");
    request.trace_parent(Some(&REMOTE));
    let request_id = request.id().unwrap();
    let work = span!("work");
    let work_id = work.id().unwrap();
    drop(work);
    drop(request);
    let call = async_span!("call");
    let call_id = call.id().unwrap();
    drop(call);
    event!("outside");
    drain.drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());

    let read = finish(writer);
    let defs = read.callsites();
    let lanes = read.lanes();
    let (outer, inner) = (
        lanes.iter().find(|l| l.depth == 0).unwrap(),
        lanes.iter().find(|l| l.depth == 1).unwrap(),
    );
    let (_, _, request) = outer
        .items
        .iter()
        .find(|(_, _, m)| m.callsite == named(&defs, "request").id)
        .unwrap();
    let trace = request.trace.unwrap();
    assert_eq!(
        (trace.trace_id, trace.parent),
        (REMOTE.trace_id, Some(REMOTE.parent_id)),
        "the request continues the remote trace"
    );
    assert_eq!(
        inner.items.first().unwrap().2.trace,
        None,
        "a nested span names no trace"
    );

    let tracks = read.tracks();
    let lane = |depth: &str| {
        tracks
            .iter()
            .find(|(_, d)| {
                dimension(d, tracks::DEPTH).as_deref() == Some(depth)
                    && dimension(d, tracks::THREAD).is_some_and(|t| t != tracks::ASYNC)
            })
            .unwrap()
            .0
    };
    let span_of = |id| id_value(trace::span_id(id).unwrap());
    let outer_ids = trace_relations(&read, lane("0"));
    assert!(
        outer_ids.contains(&(span_of(request_id), id_value(REMOTE.parent_id))),
        "the request's span id and its remote parent: {outer_ids:?}"
    );
    assert!(outer_ids.iter().all(|&(span, _)| span != 0), "every mark has a span id");
    assert_eq!(
        trace_relations(&read, lane("1")),
        [(span_of(work_id), 0)],
        "a nested span has its id and no remote parent"
    );
    let (async_lane, _) = tracks
        .iter()
        .find(|(_, d)| dimension(d, tracks::THREAD).as_deref() == Some(tracks::ASYNC))
        .unwrap();
    assert_eq!(trace_relations(&read, *async_lane), [(span_of(call_id), 0)]);
    let item = read.items(*async_lane).remove(0);
    assert_eq!(
        AsyncMarkItemOwned::from_ww_bytes_owned(&item.payload)
            .unwrap()
            .mark
            .trace,
        None
    );

    let puts = read.puts(tracks::SPAN_IDS);
    assert_eq!(puts.len(), 1, "one key: {puts:?}");
    let ids = SpanIds::from_ww_bytes(&puts.first().unwrap().1).unwrap();
    assert_eq!(
        ids.mark_id(trace::span_id(request_id).unwrap()),
        Some(MarkId {
            thread: ThreadId::new(request_id.thread.get()).unwrap(),
            seq: request_id.seq,
        }),
        "the run's key turns a span id back into its mark"
    );
}
