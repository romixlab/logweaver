//! A trace across two processes written as Chrome trace event JSON, read back and checked for its nesting and its
//! flows between processes and threads.

use exact_units::Count;
use logweaver_query::chrome::{self, EVENTS_MAX};
use logweaver_query::trace::Joined;
use logweaver_redact::{ExportKey, Policy};
use serde_json::Value;

use crate::trace::{PLAN_LABEL, PLAN_TOKEN, named, runs_and_traced_in};

/// `trace`'s nodes, read with `runs`, as parsed JSON events: at most `cap` of them.
fn events(root: &std::path::Path, cap: Count<exact_units::units::Item, u32>) -> (Vec<Value>, chrome::Written) {
    let (runs, trace) = runs_and_traced_in(root, false, None);
    let mut out = Vec::new();
    let written = chrome::write(&trace, &runs, &Policy::Shape, cap, &mut out).unwrap();
    let events: Vec<Value> = serde_json::from_slice(&out).unwrap();
    (events, written)
}

/// The one event of `events` whose name is `name` and whose `ph` is `ph`.
fn find<'a>(events: &'a [Value], ph: &str, name: &str) -> &'a Value {
    events.iter().find(|e| e["ph"] == ph && e["name"] == name).unwrap()
}

#[test]
fn a_trace_s_nodes_write_as_valid_json_events() {
    let root = tempfile::tempdir().unwrap();
    let (events, written) = events(root.path(), EVENTS_MAX);
    assert!(!written.truncated);
    assert_eq!(written.nodes, 6, "job, job.plan, node.unit, 2 node.chunk, job.worker");
    assert!(events.iter().all(|e| e.is_object()), "every event is a JSON object");
    assert!(
        events.iter().any(|e| e["ph"] == "M" && e["name"] == "process_name"),
        "a process is named"
    );
    assert!(
        events.iter().any(|e| e["ph"] == "M" && e["name"] == "thread_name"),
        "a thread is named"
    );
}

#[test]
fn a_span_nested_in_its_parent_lies_within_it_on_the_same_track() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = events(root.path(), EVENTS_MAX);
    let job = find(&events, "X", "job");
    let plan = find(&events, "X", "job.plan");
    assert_eq!(job["pid"], plan["pid"], "nested in its parent's process");
    assert_eq!(job["tid"], plan["tid"], "nested in its parent's thread");
    let (job_start, job_dur) = (job["ts"].as_f64().unwrap(), job["dur"].as_f64().unwrap());
    let plan_start = plan["ts"].as_f64().unwrap();
    assert!(
        plan_start >= job_start && plan_start <= job_start + job_dur,
        "nested within its parent's span"
    );
}

/// The `"s"`/`"f"` flow pair ending at the event uniquely found by `pid`/`tid`: the start, then the finish.
fn flow_into<'a>(events: &'a [Value], pid: &Value, tid: &Value) -> (&'a Value, &'a Value) {
    let finish = events
        .iter()
        .find(|e| e["ph"] == "f" && &e["pid"] == pid && &e["tid"] == tid)
        .unwrap();
    let start = events
        .iter()
        .find(|e| e["ph"] == "s" && e["id"] == finish["id"])
        .unwrap();
    (start, finish)
}

#[test]
fn a_span_continued_in_another_process_flows_from_its_parent() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = events(root.path(), EVENTS_MAX);
    let job = find(&events, "X", "job");
    let unit = find(&events, "X", "node.unit");
    assert_ne!(job["pid"], unit["pid"], "the unit is the node's process");

    let (start, finish) = flow_into(&events, &unit["pid"], &unit["tid"]);
    assert_eq!(start["pid"], job["pid"], "the flow starts at the job's process");
    assert_eq!(start["tid"], job["tid"], "the flow starts at the job's thread");
    assert_eq!(finish["bp"], "e", "the binding point is on the finish event only");
}

#[test]
fn a_span_caused_by_another_thread_flows_from_it_in_the_same_process() {
    let root = tempfile::tempdir().unwrap();
    let (events, _) = events(root.path(), EVENTS_MAX);
    let job = find(&events, "X", "job");
    let worker = find(&events, "X", "job.worker");
    assert_eq!(job["pid"], worker["pid"], "caused in the same process");
    assert_ne!(job["tid"], worker["tid"], "on another thread");

    let (start, finish) = flow_into(&events, &worker["pid"], &worker["tid"]);
    assert_eq!(start["pid"], job["pid"]);
    assert_eq!(start["tid"], job["tid"]);
    assert_eq!(finish["bp"], "e", "the binding point is on the finish event only");
}

#[test]
fn a_private_value_is_in_the_file_only_when_kept_and_a_secret_never() {
    let root = tempfile::tempdir().unwrap();
    let (runs, trace) = runs_and_traced_in(root.path(), false, None);
    let key = ExportKey::new([1; logweaver_redact::EXPORT_KEY_LEN]);
    for policy in [Policy::Keep, Policy::Shape, Policy::Hash(key), Policy::Drop] {
        let mut out = Vec::new();
        chrome::write(&trace, &runs, &policy, EVENTS_MAX, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains(PLAN_TOKEN), "the secret under {policy:?}");
        assert_eq!(text.contains(PLAN_LABEL), matches!(policy, Policy::Keep), "{policy:?}");

        let events: Vec<Value> = serde_json::from_str(&text).unwrap();
        let args = &find(&events, "X", "job.plan")["args"];
        assert_eq!(args["token"], "<secret>", "a secret field is named under {policy:?}");
        match policy {
            Policy::Keep => assert_eq!(args["label"], PLAN_LABEL),
            Policy::Shape => assert_eq!(args["label"], "<text, 13 bytes>"),
            Policy::Hash(_) => assert!(args["label"].as_str().unwrap().starts_with("<hash ")),
            Policy::Drop => assert!(args.get("label").is_none(), "left out"),
        }
        let job = &find(&events, "X", "job")["args"];
        assert_eq!(job["pass"], 3, "a kept number stays a number under {policy:?}");
    }
}

#[test]
fn the_cap_truncates_and_says_so() {
    let root = tempfile::tempdir().unwrap();
    let (events, written) = events(root.path(), Count::new(1));
    assert!(written.truncated);
    assert_eq!(written.nodes, 1);
    assert_eq!(events.iter().filter(|e| e["ph"] == "X" || e["ph"] == "i").count(), 1);
}

#[test]
fn a_root_continuing_a_span_no_run_holds_names_it_in_its_args() {
    let upstream = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let root = tempfile::tempdir().unwrap();
    let (runs, trace) = runs_and_traced_in(root.path(), true, Some(upstream));
    let [(_, job)] = named(&trace, "job").try_into().unwrap();
    assert!(
        matches!(job.joined, Joined::Root { remote_parent: Some(_) }),
        "the node's run comes first, but its unit continues the job, which the home's run holds"
    );
    let mut out = Vec::new();
    chrome::write(&trace, &runs, &Policy::Shape, EVENTS_MAX, &mut out).unwrap();
    let events: Vec<Value> = serde_json::from_slice(&out).unwrap();
    let job_event = find(&events, "X", "job");
    let remote_parent_span = job_event.get("args").and_then(|a| a.get("remoteParentSpan"));
    assert!(remote_parent_span.is_some_and(Value::is_string));
}
