//! Runs of two processes joined: a span continued in another process finds its remote parent there, and a span
//! fanning in names the other requests it serves by links.

use std::path::Path;
use std::process::{Command, Stdio};

use eventfull_store::{ChainReader, ProjectFile, ProjectPieces, ReadMode, RunReader};
use logweaver_core::{SpanId, parse_traceparent};
use logweaver_marks::trace::{TRACEPARENT_ENV, TraceContext, TraceParent};
use logweaver_marks::{Callsite, span};
use logweaver_query::join::{Mark, Parent, Runs};

/// The run file a child writes into.
const RUN: &str = "LOGWEAVER_TEST_JOIN_RUN";
/// The contexts the node's batch serves: it continues the first and links the second.
const SERVED: [&str; 2] = ["LOGWEAVER_TEST_JOIN_A", "LOGWEAVER_TEST_JOIN_B"];
/// The prefix of a line of the home child that hands on a context.
const HANDED: &str = "handed ";

/// The child: the home process, which starts two requests and prints their contexts, or the node, which serves both
/// in one batch.
#[test]
#[ignore = "the child of the join tests; does nothing when run alone"]
fn join_child() {
    let Some(path) = std::env::var_os(RUN) else {
        return;
    };
    let logging = logweaver::setup!(&path).start().unwrap();
    let served: Vec<TraceContext> = SERVED
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .map(|v| parse_traceparent(&v).unwrap())
        .collect();
    if let [a, b] = served.as_slice() {
        static LINK: Callsite = Callsite::instant("node.link");
        let mut batch = span!("node.batch");
        batch.trace_parent(Some(a));
        logweaver_marks::instant(&LINK).trace_parent(Some(b));
        drop(span!("node.step"));
    } else {
        for _ in SERVED {
            let mut request = span!("home.request");
            request.new_trace();
            println!("{HANDED}{}", TraceParent(request.context().unwrap()));
        }
    }
    logging.finish().unwrap();
}

/// Runs this test binary's `join_child` into `path` with `env`, without the build's environment; its stdout.
fn child(path: &Path, env: &[(&str, String)]) -> String {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "join::join_child",
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ]);
    for (k, _) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| {
            k.starts_with("CARGO") || k.starts_with("NEXTEST") || k.starts_with("LOGWEAVER") || k == TRACEPARENT_ENV
        }) {
            cmd.env_remove(k);
        }
    }
    cmd.env(RUN, path)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env(logweaver_marks::FILTER_ENV, "info")
        .stderr(Stdio::null());
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", out.status);
    String::from_utf8(out.stdout).unwrap()
}

/// The first run of the project file at `path`.
fn chain(path: &Path) -> ChainReader<ProjectPieces> {
    let project = ProjectFile::read_state(path).unwrap();
    let id = *project.runs.keys().next().unwrap();
    RunReader::open(path, id, ReadMode::Prefix).unwrap().events
}

/// The home's run and the node's, with the contexts of the two requests the home handed on.
fn two_runs(root: &Path) -> ([TraceContext; 2], [ChainReader<ProjectPieces>; 2]) {
    let (home, node) = (root.join("home.wwt"), root.join("node.wwt"));
    let out = child(&home, &[]);
    let handed: Vec<String> = out
        .lines()
        .filter_map(|l| l.split_once(HANDED).map(|(_, tp)| tp.to_owned()))
        .collect();
    let handed: [String; 2] = handed.try_into().unwrap();
    let env: Vec<(&str, String)> = SERVED.into_iter().zip(handed.iter().cloned()).collect();
    child(&node, &env);
    let contexts = handed.map(|tp| parse_traceparent(&tp).unwrap());
    (contexts, [chain(&home), chain(&node)])
}

fn found(runs: &Runs<ProjectPieces>, span: SpanId) -> Mark {
    runs.span(span).unwrap().unwrap()
}

#[test]
fn a_span_finds_its_remote_parent_and_its_links_in_the_runs_of_two_processes() {
    let root = tempfile::tempdir().unwrap();
    let (contexts, chains) = two_runs(root.path());
    let runs = Runs::new(chains).unwrap();
    let [a, b] = contexts.map(|c| found(&runs, c.parent_id));
    assert_eq!((a.run, b.run, a.depth), (0, 0, 0), "both requests are the home's spans");
    assert_eq!(runs.remote_parent(&a).unwrap(), None, "a request starts its trace");

    let [batch] = runs.continued_by(&a).unwrap().try_into().unwrap();
    let batch = &batch;
    assert_eq!(
        (batch.run, batch.depth),
        (1, 0),
        "the node's batch continues the first request"
    );
    assert_eq!(
        runs.remote_parent(batch).unwrap(),
        Some(Parent::Found(Box::new(a.clone())))
    );
    assert_eq!(found(&runs, batch.span), *batch, "the batch is found by its own id");

    let [link] = runs.links(batch).unwrap().try_into().unwrap();
    let link = &link;
    assert_eq!(
        (link.run, link.depth, link.start),
        (1, 1, link.end),
        "the link is an instant in the batch"
    );
    assert_eq!(
        runs.remote_parent(link).unwrap(),
        Some(Parent::Found(Box::new(b.clone())))
    );
    assert_eq!(
        runs.continued_by(&b).unwrap(),
        std::slice::from_ref(link),
        "the second request finds the link"
    );
    assert_eq!(
        runs.enclosing(link).unwrap().as_ref(),
        Some(batch),
        "and through it the batch"
    );
    assert_eq!(runs.enclosing(batch).unwrap(), None, "the batch is at depth 0");
}

#[test]
fn a_remote_parent_whose_run_is_not_given_is_absent() {
    let root = tempfile::tempdir().unwrap();
    let ([first, _], chains) = two_runs(root.path());
    let both = Runs::new(chains).unwrap();
    let a = found(&both, first.parent_id);
    let [batch] = both.continued_by(&a).unwrap().try_into().unwrap();

    let node = Runs::new(both.into_chains().skip(1)).unwrap();
    assert_eq!(node.span(a.span).unwrap(), None, "the home's spans are in no run given");
    let batch = found(&node, batch.span);
    assert_eq!(
        node.remote_parent(&batch).unwrap(),
        Some(Parent::Absent(a.span)),
        "the batch names the home's request by its id"
    );
}
