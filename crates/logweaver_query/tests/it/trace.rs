//! A trace read across the runs of two processes: a job that plans, hands a unit of work to a node process and to a
//! worker thread, read as one tree with its times, its critical path and its sums.

use std::path::Path;

use eventfull_store::ProjectPieces;
use logweaver_core::{TraceId, parse_traceparent};
use logweaver_marks::span;
use logweaver_marks::trace::TraceParent;
use logweaver_query::join::Runs;
use logweaver_query::trace::{Joined, Node, NodeId, Trace};
use logweaver_redact::{ExportKey, Policy};

use crate::{chain, child, text};

/// The run file a child writes into.
const RUN: &str = "LOGWEAVER_TEST_TRACE_RUN";
/// The node's run file, which the home hands to the node it starts.
const NODE_RUN: &str = "LOGWEAVER_TEST_TRACE_NODE_RUN";
/// The context the node continues.
const UNIT: &str = "LOGWEAVER_TEST_TRACE_UNIT";
/// A context the home's job continues, from a process whose run is not read.
const UPSTREAM: &str = "LOGWEAVER_TEST_TRACE_UPSTREAM";
/// The prefix of the home's line that names the trace.
const STARTED: &str = "started ";
/// The private value of the job's plan.
pub(crate) const PLAN_LABEL: &str = "north-archive";
/// The secret value of the job's plan.
pub(crate) const PLAN_TOKEN: &str = "k3y-9f27";

/// The child: the home, whose job plans, runs a unit on a node process and one on a worker thread; or the node,
/// which runs the unit it is handed in two chunks.
#[test]
#[ignore = "the child of the trace tests; does nothing when run alone"]
fn trace_child() {
    let Some(path) = std::env::var_os(RUN) else {
        return;
    };
    let logging = logweaver::setup!(&path).start().unwrap();
    if let Ok(unit) = std::env::var(UNIT) {
        let parent = parse_traceparent(&unit).unwrap();
        let mut unit = span!("node.unit", pc = "pc1");
        unit.trace_parent(Some(&parent));
        for chunk in 0..2_u64 {
            drop(span!("node.chunk", chunk));
        }
    } else {
        let mut job = span!("job", pass = 3_u64);
        if let Ok(upstream) = std::env::var(UPSTREAM) {
            job.trace_parent(Some(&parse_traceparent(&upstream).unwrap()));
        }
        let context = job.context().unwrap();
        println!("{STARTED}{}", TraceParent(context));
        {
            let mut other = span!("other");
            other.new_trace();
        }
        drop(span!("job.plan", label: str private = PLAN_LABEL, token: str secret = PLAN_TOKEN));
        let node = std::env::var(NODE_RUN).unwrap();
        child(
            "trace::trace_child",
            &[(RUN, node), (UNIT, TraceParent(context).to_string())],
        );
        let cause = job.id();
        std::thread::scope(|s| {
            s.spawn(|| {
                let mut worker = span!("job.worker");
                worker.caused_by(cause);
            });
        });
    }
    logging.finish().unwrap();
}

/// The runs of the home's job and the home's job's trace, read from the home's run and the node's, given in that
/// order or the other; the job continues `upstream` when given.
pub(crate) fn runs_and_traced_in(
    root: &Path,
    node_first: bool,
    upstream: Option<&str>,
) -> (Runs<ProjectPieces>, Trace) {
    let (home, node) = (root.join("home.wwt"), root.join("node.wwt"));
    let mut env = vec![(RUN, text(&home)), (NODE_RUN, text(&node))];
    env.extend(upstream.map(|u| (UPSTREAM, u.to_owned())));
    let out = child("trace::trace_child", &env);
    let started = out.lines().find_map(|l| l.split_once(STARTED)).unwrap().1;
    let id: TraceId = parse_traceparent(started).unwrap().trace_id;
    let mut chains = [chain(&home), chain(&node)];
    if node_first {
        chains.reverse();
    }
    let runs = Runs::new(chains).unwrap();
    let trace = Trace::read(&runs, id).unwrap().unwrap();
    (runs, trace)
}

/// The trace of the home's job, read from the home's run and the node's, given in that order or the other; the job
/// continues `upstream` when given.
pub(crate) fn traced_in(root: &Path, node_first: bool, upstream: Option<&str>) -> Trace {
    runs_and_traced_in(root, node_first, upstream).1
}

pub(crate) fn traced(root: &Path) -> Trace {
    traced_in(root, false, None)
}

pub(crate) fn named<'a>(trace: &'a Trace, name: &str) -> Vec<(NodeId, &'a Node)> {
    let nodes = trace.nodes.iter().enumerate().map(|(i, n)| (NodeId(i), n));
    nodes.filter(|(_, n)| n.name() == Some(name)).collect()
}

fn span_of(node: &Node) -> u64 {
    node.end.0.abs_diff(node.start.0)
}

#[test]
fn a_trace_reads_as_one_tree_across_processes_and_threads() {
    let root = tempfile::tempdir().unwrap();
    let trace = traced(root.path());
    let [(job_id, job)] = named(&trace, "job").try_into().unwrap();
    assert_eq!(trace.roots, [job_id], "the job starts the trace");
    assert_eq!(job.joined, Joined::Root { remote_parent: None });
    assert!(named(&trace, "other").is_empty(), "a span of another trace is left out");

    let children: Vec<(Option<&str>, Joined)> = job
        .children
        .iter()
        .map(|c| trace.node(*c).unwrap())
        .map(|c| (c.name(), c.joined))
        .collect();
    assert_eq!(
        children,
        [
            (Some("job.plan"), Joined::Nested),
            (Some("node.unit"), Joined::Continued),
            (Some("job.worker"), Joined::Caused),
        ],
        "nested, then continued, then caused"
    );
    let [(unit_id, unit)] = named(&trace, "node.unit").try_into().unwrap();
    assert_eq!(
        (unit.mark.run, unit.parent),
        (1, Some(job_id)),
        "the unit is the node's"
    );
    let chunks = named(&trace, "node.chunk");
    assert_eq!(chunks.len(), 2);
    assert!(
        chunks
            .iter()
            .all(|(_, c)| c.parent == Some(unit_id) && c.joined == Joined::Nested)
    );

    for node in &trace.nodes {
        assert_eq!(
            node.total.get(),
            span_of(node),
            "one host: a node's clock is the trace's"
        );
        assert_eq!(node.error.get(), 0, "one host: no error");
    }
    let chunked: u64 = chunks.iter().map(|(_, c)| span_of(c)).sum();
    assert_eq!(unit.self_time.get(), span_of(unit) - chunked);
    let parts: u64 = job.children.iter().map(|c| span_of(trace.node(*c).unwrap())).sum();
    assert_eq!(
        job.self_time.get(),
        span_of(job) - parts,
        "the job's parts run one after another"
    );
}

#[test]
fn the_critical_path_walks_the_parts_in_turn_and_covers_the_root() {
    let root = tempfile::tempdir().unwrap();
    let trace = traced(root.path());
    let [job_id] = trace.roots.as_slice().try_into().unwrap();
    let job = trace.node(job_id).unwrap();
    let path = trace.critical_path(job_id);

    assert_eq!(path.first().unwrap().start, job.start);
    assert_eq!(path.last().unwrap().end, job.end);
    for (a, b) in path.iter().zip(path.iter().skip(1)) {
        assert_eq!(a.end, b.start, "the steps follow each other: {a:?} {b:?}");
    }
    let mut names: Vec<&str> = path
        .iter()
        .map(|s| trace.node(s.node).unwrap().name().unwrap())
        .filter(|n| *n != "job" && *n != "node.unit")
        .collect();
    names.dedup();
    assert_eq!(names, ["job.plan", "node.chunk", "job.worker"]);
    let chunks = path
        .iter()
        .filter(|s| trace.node(s.node).unwrap().name() == Some("node.chunk"));
    assert_eq!(chunks.count(), 2, "both chunks are on the path");
    assert_eq!(trace.critical_path(NodeId(trace.nodes.len())), [], "no such node");
}

#[test]
fn sums_group_by_callsite_and_fields_inherited_across_processes() {
    let root = tempfile::tempdir().unwrap();
    let trace = traced(root.path());
    let sums = trace.sums(&["pass", "pc"], &Policy::Keep);
    let chunk = sums.iter().find(|s| s.name.as_deref() == Some("node.chunk")).unwrap();
    assert_eq!(chunk.key, [Some("3".to_owned()), Some("pc1".to_owned())]);
    assert_eq!(chunk.count.get(), 2);
    let job = sums.iter().find(|s| s.name.as_deref() == Some("job")).unwrap();
    assert_eq!(job.key, [Some("3".to_owned()), None], "the job names no pc");
    assert_eq!(sums.iter().map(|s| s.count.get()).sum::<u64>(), 6);
    let total: u64 = trace.nodes.iter().map(|n| n.self_time.get()).sum();
    assert_eq!(sums.iter().map(|s| s.self_time.get()).sum::<u64>(), total);
    assert!(sums.is_sorted_by(|a, b| a.self_time >= b.self_time));
}

/// The keys of the sums of `trace` by `fields` under `policy`, by callsite name.
fn keys(trace: &Trace, fields: &[&str], policy: &Policy, name: &str) -> Vec<Vec<Option<String>>> {
    let sums = trace.sums(fields, policy).into_iter();
    let named = sums.filter(|s| s.name.as_deref() == Some(name));
    named.map(|s| s.key).collect()
}

#[test]
fn a_private_value_is_in_no_key_unless_the_policy_keeps_it() {
    let root = tempfile::tempdir().unwrap();
    let trace = traced(root.path());
    let key = |policy: &Policy| keys(&trace, &["label"], policy, "job.plan");
    assert_eq!(key(&Policy::Keep), [[Some(PLAN_LABEL.to_owned())]]);
    assert_eq!(key(&Policy::Shape), [[Some("<text, 13 bytes>".to_owned())]]);
    assert_eq!(key(&Policy::Drop), [[None]]);
    let hash = Policy::Hash(ExportKey::new([7; 32]));
    let [hashed] = key(&hash).try_into().unwrap();
    assert!(
        hashed.iter().flatten().all(|k| k.starts_with("<hash ")) && hashed != [None],
        "{hashed:?}"
    );
    // An unmarked text is private too, in the nodes that inherit it as well
    let chunk = keys(&trace, &["pc"], &Policy::Shape, "node.chunk");
    assert_eq!(chunk, [[Some("<text, 3 bytes>".to_owned())]]);
}

#[test]
fn a_secret_field_reads_as_secret_in_a_key_under_every_policy() {
    let root = tempfile::tempdir().unwrap();
    let trace = traced(root.path());
    for policy in [Policy::Keep, Policy::Shape, Policy::Drop] {
        let key = keys(&trace, &["token"], &policy, "job.plan");
        assert_eq!(key, [[Some("<secret>".to_owned())]], "{policy:?}");
    }
}

#[test]
fn a_trace_continued_from_a_run_not_read_roots_where_the_runs_start_it() {
    let upstream = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let root = tempfile::tempdir().unwrap();
    let trace = traced_in(root.path(), true, Some(upstream));
    let roots: Vec<(Option<&str>, Joined)> = trace
        .roots
        .iter()
        .map(|r| trace.node(*r).unwrap())
        .map(|r| (r.name(), r.joined))
        .collect();
    let remote_parent = Some(parse_traceparent(upstream).unwrap().parent_id);
    assert_eq!(
        roots,
        [(Some("job"), Joined::Root { remote_parent })],
        "the node's run comes first, but its unit continues the job, which the home's run holds"
    );
    assert_eq!(trace.nodes.len(), 6);
}
