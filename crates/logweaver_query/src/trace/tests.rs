//! Self time and the critical path over trees built in place.

use eventfull_core::TrackId;
use eventfull_time::{ClockKey, Tick};
use exact_units::Nanos;
use logweaver_core::{
    ArgKind, CallsiteDefOwned, CallsiteId, FieldDefOwned, Level, MarkId, MarkItemOwned, MarkKind, Privacy, SpanId,
    ThreadId, TraceId, ValueKind,
};
use logweaver_redact::Policy;
use shrink_wrap::prelude::*;

use super::{Arc, Joined, Node, NodeId, Step, Trace};
use crate::join::Mark;

/// A trace of nodes given as start, end and parent, on one clock.
fn trace(nodes: &[(i64, i64, Option<usize>)]) -> Trace {
    let mut trace = Trace {
        id: TraceId([1; 16]),
        clock: ClockKey(1),
        nodes: Vec::new(),
        roots: Vec::new(),
    };
    for (i, &(start, end, parent)) in nodes.iter().enumerate() {
        let mark = Mark {
            run: 0,
            track: TrackId(0),
            ordinal: u64::try_from(i).unwrap(),
            span: SpanId([1; 8]),
            id: MarkId {
                thread: ThreadId::new(1).unwrap(),
                seq: exact_units::Seq::new(u64::try_from(i).unwrap()),
            },
            depth: 0,
            asynchronous: false,
            clock: ClockKey(1),
            start: Tick(start),
            end: Tick(end),
            item: MarkItemOwned {
                callsite: CallsiteId::new(1).unwrap(),
                seq: exact_units::Seq::new(0),
                cause: None,
                args_lost: false,
                args: Vec::new(),
                trace: None,
            },
        };
        let found = super::Found {
            mark,
            parent: parent.map(NodeId),
            joined: parent.map_or(Joined::Root { remote_parent: None }, |_| Joined::Nested),
        };
        let total = Nanos::new(end.abs_diff(start));
        let id = NodeId(trace.nodes.len());
        match parent.and_then(|p| trace.nodes.get_mut(p)) {
            Some(parent) => parent.children.push(id),
            None => trace.roots.push(id),
        }
        trace.nodes.push(Node {
            mark: found.mark,
            site: None,
            parent: found.parent,
            joined: found.joined,
            children: Vec::new(),
            start: Tick(start),
            end: Tick(end),
            error: Nanos::new(0),
            total,
            self_time: Nanos::new(0),
        });
    }
    trace.self_times();
    trace
}

fn steps(trace: &Trace) -> Vec<(usize, i64, i64)> {
    trace
        .critical_path(NodeId(0))
        .iter()
        .map(|s| (s.node.0, s.start.0, s.end.0))
        .collect()
}

#[test]
fn self_time_leaves_out_the_union_of_the_children_within_the_node() {
    // children overlap (10..40, 30..50) and one outlives the root (90..120)
    let trace = trace(&[(0, 100, None), (10, 40, Some(0)), (30, 50, Some(0)), (90, 120, Some(0))]);
    let [root, _, _, late]: &[Node; 4] = trace.nodes.as_slice().try_into().unwrap();
    assert_eq!(root.self_time.get(), 50, "100 less 10..50 and 90..100");
    assert_eq!(late.self_time.get(), 30, "a leaf works all its time");
}

#[test]
fn the_path_takes_the_child_that_ends_last_and_clips_the_one_before_to_its_start() {
    // the root waits on 50..80, then on 20..45, then on 10..40 until 20, where 20..45 started
    let trace = trace(&[(0, 100, None), (10, 40, Some(0)), (20, 45, Some(0)), (50, 80, Some(0))]);
    let path = [
        (0, 0, 10),
        (1, 10, 20),
        (2, 20, 45),
        (0, 45, 50),
        (3, 50, 80),
        (0, 80, 100),
    ];
    assert_eq!(steps(&trace), path);
}

#[test]
fn the_path_clips_a_child_to_its_parent_and_enters_grandchildren() {
    // the child runs past the root's end and before its start; its own child is on the path
    let trace = trace(&[(10, 100, None), (0, 120, Some(0)), (40, 60, Some(1)), (50, 50, Some(0))]);
    assert_eq!(steps(&trace), [(1, 10, 40), (2, 40, 60), (1, 60, 100)]);
    assert_eq!(
        trace.critical_path(NodeId(2)),
        [Step {
            node: NodeId(2),
            start: Tick(40),
            end: Tick(60)
        }],
        "any node roots a path"
    );
}

#[test]
fn a_dropped_value_is_not_replaced_by_the_one_of_a_node_above() {
    let mut trace = trace(&[(0, 100, None), (10, 40, Some(0)), (15, 20, Some(1))]);
    // The root's value is plain, its child's private; the grandchild has no field
    let marks = [
        ("job", Some((Privacy::Plain, "north"))),
        ("step", Some((Privacy::Private, "south"))),
        ("part", None),
    ];
    for (node, (name, field)) in trace.nodes.iter_mut().zip(marks) {
        let fields = field.iter().map(|(privacy, _)| FieldDefOwned {
            name: "pc".to_owned(),
            kind: ArgKind::Str,
            privacy: *privacy,
        });
        node.site = Some(Arc::new(CallsiteDefOwned {
            id: CallsiteId::new(1).unwrap(),
            name: name.to_owned(),
            kind: MarkKind::Span,
            level: Level::Info,
            target: "app".to_owned(),
            file: "src/app.rs".to_owned(),
            line: 1,
            message: String::new(),
            fields: MaxLen::new(fields.collect::<Vec<_>>()).unwrap(),
        }));
        if let Some((_, value)) = field {
            node.mark.item.args = vec![ValueKind::Str.tag(0).unwrap(), u8::try_from(value.len()).unwrap()];
            node.mark.item.args.extend_from_slice(value.as_bytes());
        }
    }
    let keys = |policy: &Policy| {
        let mut keys: Vec<_> = trace
            .sums(&["pc"], policy)
            .into_iter()
            .map(|s| (s.name, s.key))
            .collect();
        keys.sort();
        keys
    };
    let expected = |values: [(&str, Option<&str>); 3]| {
        values.map(|(name, value)| (Some(name.to_owned()), vec![value.map(str::to_owned)]))
    };
    let kept = expected([("job", Some("north")), ("part", Some("south")), ("step", Some("south"))]);
    assert_eq!(keys(&Policy::Keep), kept);
    let dropped = expected([("job", Some("north")), ("part", None), ("step", None)]);
    assert_eq!(keys(&Policy::Drop), dropped, "neither names the root's");
}
