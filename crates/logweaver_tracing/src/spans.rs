//! The state of open spans outside the slabs of [`crate::slots`], in shards by their id: the slow path, under locks.

use std::collections::HashMap;
use std::num::NonZeroU64;
use std::sync::{Mutex, MutexGuard};

use logweaver_marks::{Callsite, MarkId};
use tracing_core::Metadata;

use crate::SPANS_OPEN_MAX;
use crate::callsites::{Spread, lock};
use crate::ids::{SHARDS, shard};
use crate::traces;
use crate::values::Kept;

/// An open span: from its creation until its last handle is dropped.
pub(crate) struct State {
    pub(crate) meta: &'static Metadata<'static>,
    pub(crate) callsite: &'static Callsite,
    /// Handles to it: one from its creation, one more per clone.
    pub(crate) refs: u64,
    /// Its parent's latest mark when it was made, if it had one.
    pub(crate) cause: Option<MarkId>,
    /// Its own latest mark, the cause of the children made while it is not entered on their thread.
    pub(crate) last: Option<MarkId>,
    /// The trace it belongs to.
    pub(crate) trace: traces::Cell,
    pub(crate) values: Kept,
}

type Map = HashMap<NonZeroU64, State, Spread>;

/// One shard, on cache lines of its own so that threads on neighbouring shards do not share a line.
#[repr(align(128))]
struct Shard(Mutex<Map>);

/// Spans one shard holds at most.
#[expect(clippy::integer_division, reason = "SPANS_OPEN_MAX is a multiple of SHARDS")]
const SHARD_MAX: usize = SPANS_OPEN_MAX / SHARDS;

/// Every open span of one subscriber.
pub(crate) struct Spans {
    shards: Box<[Shard]>,
}

impl Spans {
    pub(crate) fn new() -> Self {
        Self {
            shards: (0..SHARDS)
                .map(|_| Shard(Mutex::new(HashMap::with_hasher(Spread::default()))))
                .collect(),
        }
    }

    fn locked(&self, id: NonZeroU64) -> Option<MutexGuard<'_, Map>> {
        self.shards.get(shard(id)).map(|s| lock(&s.0))
    }

    /// Keeps `state` as span `id`'s; `false` when its shard holds [`SHARD_MAX`] spans.
    pub(crate) fn insert(&self, id: NonZeroU64, state: State) -> bool {
        let Some(mut map) = self.locked(id) else { return false };
        if map.len() >= SHARD_MAX {
            return false;
        }
        map.insert(id, state);
        true
    }

    /// Runs `f` on span `id`'s state under its shard's lock; `None` when it is not open.
    pub(crate) fn with<R>(&self, id: NonZeroU64, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let mut map = self.locked(id)?;
        map.get_mut(&id).map(f)
    }

    /// Lets go of one handle to span `id`; `true` when it was the last and the span closed.
    pub(crate) fn release(&self, id: NonZeroU64) -> bool {
        let Some(mut map) = self.locked(id) else { return false };
        let Some(state) = map.get_mut(&id) else { return false };
        state.refs = state.refs.saturating_sub(1);
        if state.refs > 0 {
            return false;
        }
        map.remove(&id);
        true
    }
}
