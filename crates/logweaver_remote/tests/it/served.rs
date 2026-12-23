//! The filter served on an in-process listener, read, replaced and boosted by the generated client.

use exact_units::{Millis, Seq};
use logweaver_marks::fakes::Collect;
use logweaver_marks::{BoostChange, Callsite, Drain, Filter, FilterOrigin, Level, set_filter, span};
use logweaver_remote::{FilterServer, link_config};
use logweaver_remote_api::{BoostRefused, FilterRefused, LogFilter};
use tokio::sync::oneshot;
use wire_weaver::CallContext;
use wire_weaver::prelude::MaxLen;
use wire_weaver_client::in_process::TokioClock;
use wire_weaver_server::Server;
use wire_weaver_server::in_process::InProcessListener;

use crate::client::FilterClient;

static READ: Callsite = Callsite::span("tape.read").at("ww_tape::read", file!(), line!());

/// The filter served on `path` until the returned sender is dropped.
fn serve(path: &str) -> oneshot::Sender<()> {
    // a whole filter text fits, as in the default of a host
    let listener = InProcessListener::new(path, 16 * 1024);
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let shutdown = async {
            let _stopped = stopped.await;
        };
        // The in-process listener never fails.
        let Ok(()) = Server::new(TokioClock::new())
            .serve(link_config(), listener, FilterServer::new, shutdown)
            .await;
    });
    stop
}

async fn connect(path: &str) -> Result<FilterClient, impl std::fmt::Debug> {
    FilterClient::config(|c| c.in_process_path(path.to_owned()))
        .connect()
        .await
}

type FilterText = MaxLen<String, { logweaver_remote_api::FILTER_TEXT_MAX }>;

fn text(directives: &str) -> Result<FilterText, wire_weaver::shrink_wrap::Error> {
    MaxLen::new(directives.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_reads_and_replaces_the_filter() {
    let _stop = serve("logweaver/replace");
    let client = connect("logweaver/replace").await.unwrap();
    let cx = CallContext::local();

    set_filter("warn".parse().unwrap());
    assert_eq!(
        &*LogFilter::filter(&client, &cx).await.unwrap(),
        "warn",
        "the filter in force"
    );

    drop(span(&READ));
    let mut drain = Drain::new();
    let mut sink = Collect::default();
    drain.drain(&mut sink);
    assert_eq!(sink.of_callsite(&READ).count(), 0, "info past warn");

    let shown = LogFilter::set_filter(&client, &cx, text("ww_tape, warn").unwrap())
        .await
        .unwrap();
    assert_eq!(&*shown, "warn,ww_tape=trace", "read back as the filter shows it");
    assert_eq!(
        logweaver_marks::filter(),
        "warn,ww_tape=trace".parse::<Filter>().unwrap(),
        "in force in the process"
    );
    drop(span(&READ));
    drain.drain(&mut sink);
    assert_eq!(sink.of_callsite(&READ).count(), 1, "turned on from outside");

    let origins: Vec<_> = sink.filters.iter().map(|c| (c.filter.to_string(), c.origin)).collect();
    assert_eq!(
        origins,
        [
            ("warn".to_owned(), FilterOrigin::Call),
            ("warn,ww_tape=trace".to_owned(), FilterOrigin::Remote),
        ],
        "each change reaches the drain's sink with who made it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_filter_names_why_and_changes_nothing() {
    let _stop = serve("logweaver/refused");
    let client = connect("logweaver/refused").await.unwrap();
    let cx = CallContext::local();
    set_filter(Filter::up_to(Level::Info));

    let cases = [
        ("a=loud", FilterRefused::Level),
        ("=info", FilterRefused::Target),
        ("a[span]=debug", FilterRefused::Unsupported),
    ];
    for (directives, why) in cases {
        let refused = LogFilter::set_filter(&client, &cx, text(directives).unwrap())
            .await
            .unwrap_err();
        assert_eq!(refused.api(), Some(&why), "{directives}");
    }
    let many: Vec<String> = (0..=logweaver_marks::DIRECTIVES_MAX).map(|i| format!("t{i}")).collect();
    let refused = LogFilter::set_filter(&client, &cx, text(&many.join(",")).unwrap())
        .await
        .unwrap_err();
    assert_eq!(refused.api(), Some(&FilterRefused::TooMany), "too many");
    assert_eq!(logweaver_marks::filter(), Filter::up_to(Level::Info), "unchanged");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filter_whose_text_grows_past_the_limit_is_refused() {
    let _stop = serve("logweaver/grows");
    let client = connect("logweaver/grows").await.unwrap();
    let cx = CallContext::local();
    set_filter(Filter::up_to(Level::Info));

    // Each target alone shows as `target=trace`: the text fits, the filter's text does not.
    let target = "t".repeat(40);
    let alone: Vec<String> = (0..logweaver_marks::DIRECTIVES_MAX)
        .map(|i| format!("{target}{i:02}"))
        .collect();
    let directives = alone.join(",");
    assert!(
        directives.len() <= logweaver_remote_api::FILTER_TEXT_MAX,
        "the text sent fits"
    );
    let refused = LogFilter::set_filter(&client, &cx, text(&directives).unwrap())
        .await
        .unwrap_err();
    assert_eq!(
        refused.api(),
        Some(&FilterRefused::TooLong),
        "shown longer than the limit"
    );
    assert_eq!(logweaver_marks::filter(), Filter::up_to(Level::Info), "unchanged");
}

type SpanName = MaxLen<String, { logweaver_remote_api::SPAN_NAME_MAX }>;

fn span_name(name: &str) -> Result<SpanName, wire_weaver::shrink_wrap::Error> {
    MaxLen::new(name.to_owned())
}

/// Long enough that no drain's clock reaches a boost's end during a test.
const LASTING: Millis<u32> = Millis::new(10 * 60 * 1000);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_boosts_the_filter_lists_and_ends_its_boosts() {
    let _stop = serve("logweaver/boost");
    let client = connect("logweaver/boost").await.unwrap();
    let cx = CallContext::local();
    set_filter("warn".parse().unwrap());
    let mut drain = Drain::new();
    let mut sink = Collect::default();
    drain.drain(&mut sink);

    let everywhere = LogFilter::boost(&client, &cx, text("ww_tape").unwrap(), span_name("").unwrap(), LASTING)
        .await
        .unwrap();
    let inside = LogFilter::boost(
        &client,
        &cx,
        text("store=debug").unwrap(),
        span_name("tape.read").unwrap(),
        LASTING,
    )
    .await
    .unwrap();
    assert!(
        logweaver_marks::selects("ww_tape::read", Level::Trace),
        "raised in the process"
    );
    drop(span(&READ));
    drain.drain(&mut sink);
    assert_eq!(sink.of_callsite(&READ).count(), 1, "turned on from outside");

    let shown = LogFilter::boosts(&client, &cx).await.unwrap();
    let listed: Vec<_> = shown
        .iter()
        .map(|b| (b.boost, b.directives.to_string(), b.span.to_string(), b.lasting))
        .collect();
    assert_eq!(
        listed,
        [
            (everywhere, "ww_tape=trace".to_owned(), String::new(), LASTING),
            (inside, "store=debug".to_owned(), "tape.read".to_owned(), LASTING),
        ],
        "oldest first, as directives"
    );
    assert!(
        shown.iter().all(|b| b.left <= b.lasting),
        "time left within its lasting"
    );

    assert!(
        LogFilter::end_boost(&client, &cx, everywhere).await.unwrap(),
        "in force"
    );
    assert!(
        !LogFilter::end_boost(&client, &cx, everywhere).await.unwrap(),
        "ended already"
    );
    assert!(
        !logweaver_marks::selects("ww_tape::read", Level::Trace),
        "the filter before is back"
    );
    drain.drain(&mut sink);
    let origins: Vec<_> = sink
        .boosts
        .iter()
        .map(|c| match c {
            BoostChange::Start(a) => (a.id.get(), Some(a.origin)),
            BoostChange::End { boost, ended_by, .. } => (boost.get(), *ended_by),
        })
        .collect();
    assert_eq!(
        origins,
        [
            (everywhere.get(), Some(FilterOrigin::Remote)),
            (inside.get(), Some(FilterOrigin::Remote)),
            (everywhere.get(), Some(FilterOrigin::Remote)),
        ],
        "each start and end reaches the drain's sink with who made it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_boost_names_why_and_starts_nothing() {
    let _stop = serve("logweaver/boost-refused");
    let client = connect("logweaver/boost-refused").await.unwrap();
    let cx = CallContext::local();
    set_filter(Filter::up_to(Level::Info));

    let cases = [
        ("a=loud", LASTING, BoostRefused::Filter(FilterRefused::Level)),
        ("a", Millis::new(0), BoostRefused::Lasting),
        ("a", Millis::new(u32::MAX), BoostRefused::Lasting),
    ];
    for (directives, lasting, why) in cases {
        let refused = LogFilter::boost(&client, &cx, text(directives).unwrap(), span_name("").unwrap(), lasting)
            .await
            .unwrap_err();
        assert_eq!(refused.api(), Some(&why), "{directives} for {lasting:?}");
    }
    assert!(logweaver_marks::boosts().is_empty(), "none started");
    for _ in 0..logweaver_marks::BOOSTS_MAX {
        LogFilter::boost(&client, &cx, text("a").unwrap(), span_name("").unwrap(), LASTING)
            .await
            .unwrap();
    }
    let refused = LogFilter::boost(&client, &cx, text("a").unwrap(), span_name("").unwrap(), LASTING)
        .await
        .unwrap_err();
    assert_eq!(refused.api(), Some(&BoostRefused::TooMany), "past the max");
    assert!(
        !LogFilter::end_boost(&client, &cx, Seq::new(0)).await.unwrap(),
        "no boost numbered 0"
    );
}
