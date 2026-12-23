//! Threads that ran one after the other on one set of lanes: their marks are never taken for each other's.

use eventfull_store::{ChainReader, CloseAs, MemoryBound, MemoryChain, ReadMode};
use logweaver::{Settings, Writer};
use logweaver_core::SpanId;
use logweaver_marks::{Drain, Filter, Level, event, set_filter, span, trace};
use logweaver_query::join::{Mark, Runs};
use logweaver_testkit::run::{self, memory_run};

/// Runs a request on a new unnamed thread; the span ids of the request and
/// of its step.
fn request() -> [SpanId; 2] {
    let work = || {
        let mut request = span!("request");
        request.new_trace();
        let request_id = request.context().unwrap().parent_id;
        let step = span!("step");
        let step_id = trace::span_id(step.id().unwrap()).unwrap();
        step.end();
        event!("note");
        [request_id, step_id]
    };
    std::thread::spawn(work).join().unwrap()
}

fn found(runs: &Runs<MemoryChain>, id: SpanId) -> Mark {
    runs.span(id).unwrap().unwrap()
}

#[test]
fn marks_of_threads_on_one_set_of_lanes_never_nest_in_each_other() {
    set_filter(Filter::up_to(Level::Trace));
    let run = memory_run(MemoryBound::default(), logweaver::run_options(run::options())).unwrap();
    let mut writer = Writer::new(run, Settings::default()).unwrap();
    let mut drain = Drain::new();
    let mut requests = Vec::new();
    for _ in 0..3 {
        requests.push(request());
        drain.drain(&mut writer);
    }
    let run = writer.finish().unwrap();
    let chain = ChainReader::open_as(run.memory_chain().unwrap().unwrap(), ReadMode::Prefix, run.owner()).unwrap();
    run.close(CloseAs::Closed).unwrap();
    let runs = Runs::new([chain]).unwrap();

    let marks: Vec<[Mark; 2]> = requests.iter().map(|ids| ids.map(|id| found(&runs, id))).collect();
    let tracks: Vec<_> = marks.iter().map(|m| m.each_ref().map(|m| m.track)).collect();
    assert!(
        tracks.windows(2).all(|w| w.first() == w.last()),
        "one set of lanes: {tracks:?}"
    );
    for ([request, step], ids) in marks.iter().zip(&requests) {
        assert_eq!([request.span, step.span], *ids);
        assert_eq!(request.id.thread, step.id.thread);
        assert_eq!(
            runs.enclosing(step).unwrap().as_ref(),
            Some(request),
            "the request of its own thread"
        );
        assert_eq!(runs.enclosing(request).unwrap(), None);
    }
}
