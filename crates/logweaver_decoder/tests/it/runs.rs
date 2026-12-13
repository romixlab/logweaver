//! Runs written by the writer into project files, read back as the timeline reads them.

use std::path::Path;

use eventfull_core::{ItemsOwned, RunId, TrackId};
use eventfull_store::{ProjectOptions, ReadMode, RunFile, RunOptions, RunReader};
use eventfull_view::Texts;
use eventfull_view::decode::{Decoders, ItemType, Tooltip, TrackDecoder};
use logweaver::{Settings, Writer};
use logweaver_marks::{Drain, Filter, Level};
use logweaver_testkit::run::record;

/// A writer into a new project file at `path`, its run told apart by `nonce`.
pub fn writer(path: &Path, nonce: u64) -> Writer {
    logweaver_marks::set_filter(Filter::up_to(Level::Trace));
    let options = RunOptions {
        nonce,
        ..logweaver::run_options(logweaver_testkit::run::options())
    };
    let run = RunFile::create(path, ProjectOptions::deterministic(), &record(), options).unwrap();
    Writer::new(run, Settings::default()).unwrap()
}

/// Drains this thread's marks into `writer` and seals them: a reader of the run sees them.
pub fn seal(writer: &mut Writer) {
    Drain::new().drain(writer);
    writer.seal().unwrap();
}

/// Run `id` of the project file at `path`, as written so far.
pub fn open(path: &Path, id: RunId) -> RunReader {
    RunReader::open(path, id, ReadMode::Prefix).unwrap()
}

/// The lanes of `run` that hold items of type `mark`: each track's id and items.
fn lanes(run: &RunReader, mark: &ItemType) -> Vec<(TrackId, ItemsOwned)> {
    run.events
        .tracks()
        .filter_map(|(id, def)| Some((id, def?.items.clone())))
        .filter(|(_, items)| match items {
            ItemsOwned::ShrinkWrap(t) => ItemType::from(t) == *mark,
            _ => false,
        })
        .collect()
}

/// The payloads of every mark of `run`, lane after lane, and the decoder `decoders` makes for each lane.
pub fn marks(run: &RunReader, id: RunId, decoders: &Decoders) -> Vec<(TrackDecoder, Vec<Vec<u8>>)> {
    marks_of(run, (id, &logweaver_decoder::mark_type()), decoders)
}

/// [marks] of the lanes that hold items of type `mark`.
pub fn marks_of(
    run: &RunReader,
    (id, mark): (RunId, &ItemType),
    decoders: &Decoders,
) -> Vec<(TrackDecoder, Vec<Vec<u8>>)> {
    lanes(run, mark)
        .into_iter()
        .map(|(track, items)| {
            let decoder = decoders.for_run_track(&items, eventfull_view::decode::RunAt::new(id, run));
            let reads = run.chain_of(track).event_reads(track).unwrap();
            let payloads = (reads.first_ordinal().unwrap_or(0)..reads.end_ordinal())
                .map(|o| reads.with_payload(o, <[u8]>::to_vec).unwrap().unwrap())
                .collect();
            (decoder, payloads)
        })
        .collect()
}

/// The one lane of marks of `run`, as [marks] gives it.
pub fn lane(run: &RunReader, id: RunId, decoders: &Decoders) -> (TrackDecoder, Vec<Vec<u8>>) {
    let mut lanes = marks(run, id, decoders).into_iter();
    let one = lanes.next().unwrap();
    assert!(lanes.next().is_none(), "one thread, one depth");
    one
}

/// The labels of `payload`, longest first.
pub fn labels(decoder: &TrackDecoder, payload: &[u8]) -> Vec<String> {
    let mut texts = Texts::default();
    decoder.labels(payload, 0, &mut texts);
    texts.list(texts.list_since(0)).map(str::to_owned).collect()
}

/// The tooltip lines of `payload`, each as `name: value`.
pub fn tooltip(decoder: &TrackDecoder, payload: &[u8]) -> Vec<String> {
    let mut tip = Tooltip::default();
    decoder.tooltip(payload, 0, &mut tip);
    tip.items()
        .flat_map(|i| i.lines().map(|(n, v)| format!("{n}: {v}")).collect::<Vec<_>>())
        .collect()
}
