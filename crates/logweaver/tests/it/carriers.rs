//! A span's context carried to another process, whose span names it as its remote parent: through `TRACEPARENT` to
//! a child process, and through a WireWeaver call's request context to the process that serves it.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

use logweaver_core::{CallsiteDefOwned, MarkItemOwned, SpanTrace};
use logweaver_marks::trace::{self, TRACEPARENT_ENV, TraceContext, TraceParent};
use logweaver_marks::{Filter, Level, set_filter, span};
use logweaver_remote::{FilterServer, link_config};
use logweaver_remote_api::LogFilter;
use shrink_wrap::prelude::*;
use wire_weaver::CallContext;
use wire_weaver::prelude::MaxLen;
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_client::{ClientConfig, Commander, WwClient};
use wire_weaver_server::Server;
use wire_weaver_server::byte_stream::{PreambleFraming, TcpIncoming, listen};

/// The run file a child writes into.
const RUN: &str = "LOGWEAVER_TEST_CARRIERS_RUN";
/// What the child does: [`SERVE`], or else a span that continues `TRACEPARENT`.
const ROLE: &str = "LOGWEAVER_TEST_CARRIERS_ROLE";
/// The child serves the filter.
const SERVE: &str = "serve";
/// The longest message of the filter's link.
const MESSAGE_LEN_MAX: usize = 16 * 1024;

/// A client of the filter a child serves.
struct FilterClient {
    cmd: Commander,
}

impl WwClient for FilterClient {
    fn default_config() -> ClientConfig {
        ClientConfig::default()
    }

    fn try_from_cmd(cmd: Commander) -> Result<Self, wire_weaver_client::Error> {
        Ok(Self { cmd })
    }
}

mod api_client {
    wire_weaver::ww_codegen!(
        logweaver_remote_api::LogFilterApi for super::FilterClient,
        client = "std_client",
        impl_local_trait = "logweaver_remote_api::LogFilter",
    );
}

/// The child: writes into the run `RUN` names, in a span that continues `TRACEPARENT`, or serves the filter on TCP
/// until its stdin ends.
#[test]
#[ignore = "the child of the carrier tests; does nothing when run alone"]
fn carrier_child() {
    let (Some(path), Ok(role)) = (std::env::var_os(RUN), std::env::var(ROLE)) else {
        return;
    };
    let logging = logweaver::setup!(&path).start().unwrap();
    if role == SERVE {
        serve();
    } else {
        let mut job = span!("child.job");
        job.trace_parent(trace::from_env().unwrap().as_ref());
        drop(span!("child.step"));
    }
    logging.finish().unwrap();
}

/// Serves the filter on a TCP port of the loopback, which it prints, until stdin ends.
fn serve() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let incoming = TcpIncoming::bind("127.0.0.1:0").await.unwrap();
        println!("ready {}", incoming.local_addr().unwrap());
        let listener = listen(
            incoming,
            PreambleFraming::new("logweaver_remote", MESSAGE_LEN_MAX),
            TokioClock::new(),
        );
        let ended = tokio::task::spawn_blocking(|| std::io::stdin().lock().lines().count());
        let shutdown = async {
            let _lines = ended.await;
        };
        Server::new(TokioClock::new())
            .serve(link_config(), listener, FilterServer::new, shutdown)
            .await
            .unwrap();
    });
}

/// Runs this test binary's `carrier_child` as `role` into `path`, without the build's environment.
fn child(role: &str, path: &Path) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "carriers::carrier_child",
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
        .env(ROLE, role)
        .env(logweaver_marks::FILTER_ENV, "info")
        .stderr(Stdio::null());
    cmd
}

/// The marks of the run at `path` by callsite name, with the trace each names.
fn traces(path: &Path) -> Vec<(String, Option<SpanTrace>)> {
    let run = logweaver_testkit::file::read_file(path).unwrap().unwrap();
    let defs: Vec<CallsiteDefOwned> = run
        .keyed(logweaver::tracks::CALLSITES)
        .map(|v| CallsiteDefOwned::from_ww_bytes_owned(v).unwrap())
        .collect();
    run.with_dimension(logweaver::tracks::THREAD)
        .map(|i| MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap())
        .map(|m| (defs.iter().find(|d| d.id == m.callsite).unwrap().name.clone(), m.trace))
        .collect()
}

/// The trace a span continues from `parent`, as it is saved.
const fn continuing(parent: &TraceContext) -> SpanTrace {
    SpanTrace {
        trace_id: parent.trace_id,
        parent: Some(parent.parent_id),
        flags: parent.flags,
    }
}

/// The context of a new trace at a span of this process, and that its parent is the span.
fn handed_on() -> TraceContext {
    set_filter(Filter::up_to(Level::Info));
    let mut run = span!("parent.run");
    run.new_trace();
    let context = run.context().unwrap();
    assert_eq!(
        Some(context.parent_id),
        trace::span_id(run.id().unwrap()),
        "the context names the span as the parent"
    );
    context
}

#[test]
fn a_child_process_continues_the_trace_traceparent_hands_it() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("child.wwt");
    let context = handed_on();
    let status = child("traceparent", &path)
        .env(TRACEPARENT_ENV, TraceParent(context).to_string())
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{status}");

    assert_eq!(
        traces(&path),
        [
            ("child.step".to_owned(), None),
            ("child.job".to_owned(), Some(continuing(&context))),
        ],
        "the child's span names the parent's as its remote parent; the span nested in it names nothing"
    );
}

type Lines = std::io::Lines<BufReader<ChildStdout>>;

/// Reads stdout of `child` up to `ready ADDR`, after the test's name on its line: the address, and the rest.
fn ready(child: &mut Child) -> (String, Lines) {
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let addr = lines
        .by_ref()
        .map(Result::unwrap)
        .find_map(|line| line.split_once("ready ").map(|(_, addr)| addr.to_owned()))
        .unwrap();
    (addr, lines)
}

/// Closes the stdin of `child`, reads the rest of its stdout and waits for it to end well.
fn ended(mut child: Child, rest: Lines) {
    drop(child.stdin.take());
    rest.map(Result::unwrap).for_each(drop);
    let status = child.wait().unwrap();
    assert!(status.success(), "{status}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_served_call_continues_the_trace_of_its_request_context() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("server.wwt");
    let context = handed_on();
    let mut server = child(SERVE, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (addr, rest) = ready(&mut server);
    let client = FilterClient::config(|c| c.tcp(addr.clone())).connect().await.unwrap();

    let cx = CallContext::local().with_trace(context);
    let directives = MaxLen::new("info".to_owned()).unwrap();
    LogFilter::set_filter(&client, &cx, directives).await.unwrap();
    drop(client);
    ended(server, rest);

    assert_eq!(
        traces(&path),
        [("remote.set_filter".to_owned(), Some(continuing(&context)))],
        "the server's span names the caller's as its remote parent"
    );
}
