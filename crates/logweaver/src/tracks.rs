//! The run's track definitions: a lane per thread and depth, the callsite track and the loss track.

use eventfull_core::{Ends, EventsDef};
use ww_tape::{
    ClockNum, DimensionOwned, ItemsOwned, Segment, TrackDefOwned, TrackKey, TrackKindOwned, TrackNum, TrackRepeat,
    TypeRefOwned,
};

/// The key space of logweaver's tracks.
const KEY_SPACE: u64 = 0x4c57;

/// The label of the track of callsite definitions.
pub const CALLSITES: &str = "logweaver.callsites";
/// The label of the track of what the capture lost.
pub const LOSSES: &str = "logweaver.losses";
/// The dimension naming a lane's thread.
pub const THREAD: &str = "thread";
/// The dimension naming a lane's depth: how many spans of its thread were open around its records.
pub const DEPTH: &str = "depth";

/// A reference to `path`, a type of `logweaver_core`, in the bundle the run carries.
fn core_type(path: &str) -> TypeRefOwned {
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

/// A track numbered `number` on clock `clock`.
fn track(
    (number, clock): (u32, u32),
    (key, label): (TrackKey, String),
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
        repeat: TrackRepeat::Stream,
        kind,
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// The events track of thread `thread`, named `name`, at depth `depth`: spans and instants as `MarkItem`s.
pub(crate) fn lane(at: (u32, u32), (thread, name): (u32, &str), depth: u16) -> TrackDefOwned {
    let key = ww_tape::track_key(
        KEY_SPACE,
        &[
            Segment::Name("lane"),
            Segment::Index(thread),
            Segment::Index(u32::from(depth)),
        ],
    );
    track(
        at,
        (key, format!("{name} {depth}")),
        // in ascending order of name, as the store asks
        vec![dimension(DEPTH, depth.to_string()), dimension(THREAD, name.to_owned())],
        (
            ItemsOwned::ShrinkWrap(core_type("MarkItem")),
            TrackKindOwned::Events(EventsDef {
                ends: Ends::Spans,
                flags: false,
            }),
        ),
    )
}

/// An instants track `label` of `logweaver_core` type `path`.
pub(crate) fn instants(at: (u32, u32), label: &str, path: &str) -> TrackDefOwned {
    let key = ww_tape::track_key(KEY_SPACE, &[Segment::Name(label)]);
    track(
        at,
        (key, label.to_owned()),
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
