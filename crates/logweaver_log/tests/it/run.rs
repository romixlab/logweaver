//! A dependency's `log` calls, written into a run and read back as a reader of the run sees them.

use eventfull_store::{ChainReader, CloseAs, MemoryBound, ReadMode};
use logweaver::{Settings, Writer};
use logweaver_core::{Args, CallsiteDefOwned, MarkItemOwned, Value};
use logweaver_marks::{Drain, Filter, Level, set_filter};
use logweaver_testkit::run::memory_run;
use shrink_wrap::prelude::*;

use crate::install;

#[test]
fn the_log_calls_of_a_dependency_reach_the_run() {
    install();
    set_filter(Filter::up_to(Level::Debug));
    logweaver_testkit::library::read_piece(3, exact_units::Bytes::new(4096));
    let run = memory_run(
        MemoryBound::default(),
        logweaver::run_options(logweaver_testkit::run::options()),
    )
    .unwrap();
    let mut writer = Writer::new(run, Settings::default()).unwrap();
    Drain::new().drain(&mut writer);
    assert!(writer.failure().is_none(), "{:?}", writer.failure());
    let run = writer.finish().unwrap();
    let r = ChainReader::open_as(run.memory_chain().unwrap(), ReadMode::Prefix, run.owner()).unwrap();
    run.close(CloseAs::Closed).unwrap();

    let tracks: Vec<_> = r.tracks().filter_map(|(id, def)| Some((id, def?.clone()))).collect();
    let items = |label: &str| {
        let (id, _) = tracks.iter().find(|(_, d)| d.label == label).unwrap();
        r.items(*id, None).unwrap().items
    };
    let defs: Vec<CallsiteDefOwned> = items(logweaver::tracks::CALLSITES)
        .iter()
        .map(|i| CallsiteDefOwned::from_ww_bytes_owned(&i.payload).unwrap())
        .collect();
    let def = |message: &str| defs.iter().find(|d| d.message == message).unwrap();
    let (info, debug) = (def("read a piece"), def("{message}"));
    assert_eq!(info.target, "logweaver_testkit::library", "the dependency's module");
    assert_eq!(info.level, logweaver_core::Level::Info);
    assert!(info.file.ends_with("library.rs"), "its file: {}", info.file);
    let fields: Vec<_> = info.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(fields, ["piece"], "its key-value");
    assert_eq!(debug.level, logweaver_core::Level::Debug);

    let lane = tracks
        .iter()
        .find(|(_, d)| d.dimensions.iter().any(|d| d.name == logweaver::tracks::THREAD))
        .unwrap();
    let marks: Vec<MarkItemOwned> = r
        .items(lane.0, None)
        .unwrap()
        .items
        .iter()
        .map(|i| MarkItemOwned::from_ww_bytes_owned(&i.payload).unwrap())
        .collect();
    let args = |id| {
        let mark = marks.iter().find(|m| m.callsite == id).unwrap();
        Args::new(&mark.args)
            .map(|a| a.unwrap().value)
            .map(owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(args(info.id), [Some(3)], "the piece");
    assert_eq!(args(debug.id), [None], "the message");
    let debug_mark = marks.iter().find(|m| m.callsite == debug.id).unwrap();
    let text: Vec<_> = Args::new(&debug_mark.args).map(|a| a.unwrap().value).collect();
    assert_eq!(text, [Value::Str("read 4096 bytes")], "formatted");
}

/// The number a value holds; `None` for any other kind.
fn owned(value: Value<'_>) -> Option<u64> {
    match value {
        Value::U64(v) => Some(v),
        _ => None,
    }
}
