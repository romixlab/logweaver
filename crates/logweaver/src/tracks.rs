//! The run's track definitions: a lane per thread and depth, the callsite and loss tracks, the filter's and boosts'
//! tracks, and the sampler's series.
//!
//! The callsites, the filter in force and the boosts in force are state tracks: each piece of a run carries their
//! values in force at its start, so a piece read alone, its earlier pieces gone, names every mark and knows the
//! filter it was written under.

use eventfull_core::{Ends, EventsDef};
use exact_units::{Magnitude, Ratio64};
use logweaver_core::ThreadId;
use logweaver_marks::{BoostId, CallsiteId, MarkId};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{
    ClockNum, DimensionOwned, Element, ElementDesc, GridDefOwned, ItemsOwned, RelationDefOwned, RelationIndex,
    RelationValues, Segment, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat, TypeRefOwned,
};

/// The key space of logweaver's tracks.
const KEY_SPACE: u64 = 0x4c57;

/// The label of the keyed state track of callsite definitions: a `CallsiteDef` per callsite, its key
/// [`callsite_key`].
pub const CALLSITES: &str = "logweaver.callsites";
/// The label of the track of what the capture lost.
pub const LOSSES: &str = "logweaver.losses";
/// The label of the track of the filter's replaces.
pub const FILTERS: &str = "logweaver.filters";
/// The label of the state track of the filter in force: the `FilterChange` of [`FILTERS`] that put it in force.
pub const FILTER_IN_FORCE: &str = "logweaver.filter_in_force";
/// The label of the track of the level boosts' starts and ends.
pub const BOOSTS: &str = "logweaver.boosts";
/// The label of the keyed state track of the boosts in force: a boost's `BoostChange::Start`, its key [`boost_key`],
/// deleted at its end.
pub const BOOSTS_IN_FORCE: &str = "logweaver.boosts_in_force";
/// The label of the keyed state track of the async spans still open.
///
/// An `OpenSpanItem` each, its key [`open_span_key`], deleted at its end. The keys left in the run of a killed process
/// name the work it was waiting for.
pub const OPEN_SPANS: &str = "logweaver.open_spans";
/// The label of the state track of how the run's spans give their ids: one `SpanIds`, the key of the process.
pub const SPAN_IDS: &str = "logweaver.span_ids";
/// The label of the state track of the writer's limits: one `WriterLimits`.
pub const LIMITS: &str = "logweaver.limits";
/// The relation of a lane's items to their span ids.
///
/// Its value is the W3C span id of each mark as a big-endian `u64`, 0 for a mark that has none. [`SPAN_IDS`] turns
/// it back into the mark's id.
pub const TRACE_SPAN: &str = "trace.span";
/// The relation of a lane's items to their remote parents.
///
/// Its value is the span id a span continues a trace from, as [`TRACE_SPAN`] gives one; 0 for a mark that continues
/// none. A span nested in a traced span has 0: its thread and depth place it. It is not eventfull's `parent`, which
/// names an item of the run.
pub const TRACE_PARENT: &str = "trace.parent";
/// The dimension naming a lane's thread; [`ASYNC`] on a lane of async spans.
pub const THREAD: &str = "thread";
/// The thread the lanes of async spans name: they belong to none.
pub const ASYNC: &str = "async";
/// The thread the lanes of threads of any name give.
///
/// They hold threads without a name of their own, one after the other, and named ones past the names the run keeps
/// lanes for. More such lanes at one depth are `shared #2` and on.
pub const SHARED: &str = "shared";
/// The dimension naming a lane's depth: how many spans of its thread were open around its records. The lanes of async
/// spans are numbered by it, each span on the first lane that was free when it started.
pub const DEPTH: &str = "depth";
/// The dimension naming a series' group: `cpu`, `memory`, `disk`, `gpu` or `network`.
pub const GROUP: &str = "group";

/// A series' level-0 summary node holds `2^6` samples: 6.4 s at the default 100 ms.
const SUMMARY_BASE_SHIFT: u8 = 6;

/// The key of callsite `id` on the track [`CALLSITES`]: its number, big-endian, so keys sort by number.
pub fn callsite_key(id: CallsiteId) -> [u8; 4] {
    id.get().to_be_bytes()
}

/// The key of boost `id` on the track [`BOOSTS_IN_FORCE`]: its number, big-endian.
pub fn boost_key(id: BoostId) -> [u8; 8] {
    id.get().to_be_bytes()
}

/// The key of async span `id` on the track [`OPEN_SPANS`]: its opening thread and its number there, big-endian.
pub fn open_span_key(id: MarkId) -> [u8; 12] {
    let mut key = [0; 12];
    let (thread, seq) = key.split_at_mut(4);
    thread.copy_from_slice(&id.thread.get().to_be_bytes());
    seq.copy_from_slice(&id.seq.get().to_be_bytes());
    key
}

/// A reference to `path`, a type of `logweaver_core`, in the bundle the run carries.
pub(crate) fn core_type(path: &str) -> TypeRefOwned {
    TypeRefOwned {
        bundle: logweaver_core::SOURCE_API_HASH.to_vec(),
        krate: logweaver_core::CRATE.make_owned(),
        path: path.to_owned(),
        wire: logweaver_core::SOURCE_WIRE,
    }
}

fn dimension(name: &str, value: String) -> DimensionOwned {
    DimensionOwned {
        name: name.to_owned(),
        value,
    }
}

/// A track numbered `number` on clock `clock`, its items repeating as `repeat` says.
fn track(
    (number, clock): (u32, u32),
    (key, label, repeat): (TrackKey, String, TrackRepeat),
    dimensions: Vec<DimensionOwned>,
    (items, kind): (ItemsOwned, TrackKindOwned),
) -> TrackDefOwned {
    TrackDefOwned {
        number: TrackNum::new(number),
        key,
        clock: ClockNum::new(clock),
        dimensions,
        items,
        label,
        repeat,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Whether `thread`, as a lane's dimension [`THREAD`] gives it, stands for threads of no name of their own ([`SHARED`]).
pub fn is_shared(thread: &str) -> bool {
    thread
        .strip_prefix(SHARED)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(" #"))
}

/// The key of a lane at depth `depth` whose first thread was `thread`.
///
/// A thread that ended gives its lanes to a later one, so a mark also lies on a lane keyed by an earlier thread. The
/// lanes of one thread at its depths have one [`THREAD`] dimension, and no other lane of the run has it.
pub fn lane_key(thread: ThreadId, depth: u16) -> TrackKey {
    ww_tape::track_key(KEY_SPACE, &lane_segments(thread.get(), depth))
}

fn lane_segments(thread: u32, depth: u16) -> [Segment<'static>; 3] {
    [
        Segment::Name("lane"),
        Segment::Index(thread),
        Segment::Index(u32::from(depth)),
    ]
}

/// The events track of thread `thread`, named `name`, at depth `depth`: spans and instants as `MarkItem`s.
pub(crate) fn lane(at: (u32, u32), (thread, name): (u32, &str), depth: u16) -> TrackDefOwned {
    spans(at, &lane_segments(thread, depth), (name, depth), "MarkItem")
}

/// The events track of async spans at depth `depth`, as `AsyncMarkItem`s.
pub(crate) fn async_lane(at: (u32, u32), depth: u16) -> TrackDefOwned {
    let key = [Segment::Name(ASYNC), Segment::Index(u32::from(depth))];
    spans(at, &key, (ASYNC, depth), "AsyncMarkItem")
}

/// The events track keyed `key` of the spans of thread `name` at depth `depth`, its items the `logweaver_core` type
/// `path`.
fn spans(at: (u32, u32), key: &[Segment<'_>], (name, depth): (&str, u16), path: &str) -> TrackDefOwned {
    let key = ww_tape::track_key(KEY_SPACE, key);
    let mut def = track(
        at,
        (key, format!("{name} {depth}"), TrackRepeat::Stream),
        // in ascending order of name, as the store asks
        vec![dimension(DEPTH, depth.to_string()), dimension(THREAD, name.to_owned())],
        (
            ItemsOwned::ShrinkWrap(core_type(path)),
            TrackKindOwned::Events(EventsDef {
                ends: Ends::Spans,
                flags: false,
            }),
        ),
    );
    // In the order of the values the writer pushes with each item
    def.relations = [TRACE_SPAN, TRACE_PARENT].map(id_relation).into();
    def
}

/// A relation `name` whose values are W3C span ids: kept with the items, neither ordered nor indexed.
fn id_relation(name: &str) -> RelationDefOwned {
    RelationDefOwned {
        name: name.to_owned(),
        target: None,
        values: RelationValues::Stored,
        monotone: false,
        index: RelationIndex::None,
    }
}

/// An instants track `label` of `logweaver_core` type `path`, its items repeating as `repeat` says: a stream of
/// events, a state or a keyed state.
pub(crate) fn instants(at: (u32, u32), (label, repeat): (&str, TrackRepeat), path: &str) -> TrackDefOwned {
    let key = ww_tape::track_key(KEY_SPACE, &[Segment::Name(label)]);
    track(
        at,
        (key, label.to_owned(), repeat),
        Vec::new(),
        (
            ItemsOwned::ShrinkWrap(core_type(path)),
            TrackKindOwned::Events(EventsDef {
                ends: Ends::Instants,
                flags: false,
            }),
        ),
    )
}

/// The series track `label` in group `group`: one `u64` a sample, every `period` ticks of its clock.
pub(crate) fn series(at: (u32, u32), (group, label): (&str, &str), period: Ratio64) -> TrackDefOwned {
    let key = ww_tape::track_key(KEY_SPACE, &[Segment::Name("sample"), Segment::Name(label)]);
    let element = ElementDesc::of(Element::U64);
    let kind = TrackKindOwned::Series(GridDefOwned {
        channels: UNib32(1),
        period,
        scale: Magnitude::ONE,
        summaries: Some(SeriesSummarySpec {
            base_shift: SUMMARY_BASE_SHIFT,
            stats: SeriesStats::all(element),
            clip: None,
        }),
        media: None,
        axes: Vec::new(),
    });
    let items = ItemsOwned::Numbers { element, unit: None };
    track(
        at,
        (key, label.to_owned(), TrackRepeat::Stream),
        vec![dimension(GROUP, group.to_owned())],
        (items, kind),
    )
}
