//! `tracing`'s calls onto marks, by the id of a span's state: what the subscriber and the layer share.

use std::num::NonZeroU64;
use std::sync::Once;

use logweaver_marks::{Level, MarkId, trace};
use tracing_core::span::{Attributes, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata};

use crate::callsites::Made;
use crate::ids::{self, UNTRACKED};
use crate::spans::{Spans, State};
use crate::traces::{self, Trace};
use crate::values::{Kept, Visitor};
use crate::{callsites, count_cause_lost, count_span_lost, entered, slots};

/// Adds a hook to the marks' filter ([`logweaver_marks::on_replace`]) that rebuilds `tracing`'s interest cache, the
/// first time it is called.
///
/// # Panics
///
/// When it is the first call and [`logweaver_marks::HOOKS_MAX`] hooks are added already.
pub(crate) fn hook_replace() {
    static HOOKED: Once = Once::new();
    HOOKED.call_once(|| logweaver_marks::on_replace(tracing_core::callsite::rebuild_interest_cache));
}

/// Whether the filter selects the callsite of `meta`: always when it does and its marks callsite is made, never
/// otherwise.
pub(crate) fn interest(meta: &'static Metadata<'static>) -> Interest {
    let selected = logweaver_marks::selects(meta.target(), callsites::level(*meta.level()));
    if selected && callsites::of(meta).is_some() {
        Interest::always()
    } else {
        Interest::never()
    }
}

/// Whether a span or event of `meta` is recorded now.
pub(crate) fn enabled(meta: &Metadata<'_>) -> bool {
    match callsites::cached(meta) {
        Some(made) => made.callsite.is_on(),
        None => logweaver_marks::selects(meta.target(), callsites::level(*meta.level())),
    }
}

/// The most verbose level the filter selects, as `tracing`'s hint.
pub(crate) fn level_hint() -> LevelFilter {
    match logweaver_marks::max_level() {
        None => LevelFilter::OFF,
        Some(Level::Error) => LevelFilter::ERROR,
        Some(Level::Warn) => LevelFilter::WARN,
        Some(Level::Info) => LevelFilter::INFO,
        Some(Level::Debug) => LevelFilter::DEBUG,
        Some(Level::Trace) => LevelFilter::TRACE,
    }
}

/// `mark` as a slot keeps it; 0 for none, and counted when it does not fit.
fn packed(mark: Option<MarkId>) -> u64 {
    let Some(mark) = mark else { return 0 };
    mark.to_bits().unwrap_or_else(|| {
        count_cause_lost();
        0
    })
}

/// The cause a mark names: its parent's mark, unless that mark encloses it on this thread, where depth says it.
fn cause(parent: Option<MarkId>) -> Option<MarkId> {
    let enclosing = entered::current().and_then(|(_, _, mark)| mark);
    parent.filter(|p| Some(*p) != enclosing)
}

/// The state of open spans by their ids: in the slabs of [`slots`], or in locked [`Spans`] when a thread's slab is
/// full or it has none.
///
/// An id is [`UNTRACKED`] or one given by [`Recorder::make`]; every method takes any id and does nothing for one that
/// is not open.
pub(crate) struct Recorder {
    spans: Spans,
    /// Whether a span with no parent starts a trace.
    pub(crate) roots_traced: bool,
    /// The most verbose level whose events hold long arguments; warnings and errors always do.
    pub(crate) long_up_to: Level,
}

impl Recorder {
    pub(crate) fn new() -> Self {
        Self {
            spans: Spans::new(),
            roots_traced: false,
            long_up_to: Level::Warn,
        }
    }

    /// The latest mark of span `id`, for a child that names it as its parent.
    fn last_mark(&self, id: NonZeroU64) -> Option<MarkId> {
        if slots::holds(id) {
            return MarkId::from_bits(slots::get(id)?.last());
        }
        self.spans.with(id, |s| s.last).flatten()
    }

    /// The parent mark of a new span or event: its explicit parent's latest mark, or the current span's mark.
    fn parent(&self, explicit: Option<NonZeroU64>, contextual: bool) -> Option<MarkId> {
        match explicit {
            Some(parent) => self.last_mark(parent),
            None if contextual => entered::current().and_then(|(_, _, mark)| mark),
            None => None,
        }
    }

    /// The trace of a new span of `made`: the one its field [`traces::FIELD`] names, else its parent's, else that of a
    /// root.
    fn trace(&self, made: Made, span: &Attributes<'_>, explicit: Option<NonZeroU64>, parent: Option<MarkId>) -> Trace {
        if made.remote.is_some() {
            let mut remote = traces::Remote::default();
            span.record(&mut remote);
            if let Some(context) = remote.0 {
                return Trace::In(context);
            }
        }
        let around = match explicit {
            Some(id) if slots::holds(id) => slots::get(id).and_then(|s| s.trace.context()),
            Some(id) => self.spans.with(id, |s| s.trace.context()).flatten(),
            None if span.is_contextual() => trace::current(),
            None => None,
        };
        match around {
            Some(context) => Trace::In(traces::below(context, parent)),
            None if self.roots_traced => traces::root(),
            None => Trace::Without,
        }
    }

    /// Keeps a new span's state in the locked spans, when the calling thread's slab is full or it has none.
    #[cold]
    fn made_aside(&self, made: Made, cause: Option<MarkId>, trace: Trace, values: &Kept) -> Option<NonZeroU64> {
        let id = ids::next()?;
        let cell = traces::Cell::default();
        cell.set(trace);
        let state = State {
            meta: made.meta,
            callsite: made.callsite,
            refs: 1,
            cause,
            last: None,
            trace: cell,
            values: *values,
        };
        self.spans.insert(id, state).then_some(id)
    }

    /// The state of a new span, with one handle, whose explicit parent is `explicit`; `None`, counted, when it is not
    /// recorded.
    ///
    /// `tracing` makes spans only of callsites the filter selected. A span made while a replace turns its callsite
    /// off records nothing: each enter's mark checks the callsite again.
    pub(crate) fn make(&self, span: &Attributes<'_>, explicit: Option<NonZeroU64>) -> Option<NonZeroU64> {
        let Some(made) = callsites::of(span.metadata()) else {
            count_span_lost();
            return None;
        };
        let kept;
        let values = if span.values().is_empty() {
            &Kept::EMPTY
        } else {
            let mut recorded = Kept::new();
            span.record(&mut Visitor(&mut recorded));
            // The mark names the trace: its text would only take the room of other values.
            kept = made.remote.map_or(recorded, |field| recorded.without(field));
            &kept
        };
        let cause = self.parent(explicit, span.is_contextual());
        let trace = self.trace(made, span, explicit, cause);
        let id = match slots::insert(made.index, packed(cause), values) {
            Some(id) => {
                if trace != Trace::Without
                    && let Some(slot) = slots::get(id)
                {
                    slot.trace.set(trace);
                }
                Some(id)
            }
            None => self.made_aside(made, cause, trace, values),
        };
        if id.is_none() {
            count_span_lost();
        }
        id
    }

    /// Adds `values` to span `id`'s, and to its marks open on this thread.
    pub(crate) fn record(&self, id: NonZeroU64, values: &Record<'_>) {
        if id == UNTRACKED {
            return;
        }
        // Visited outside the shard's lock: a value's `Debug` may make spans of its own.
        let mut more = Kept::new();
        values.record(&mut Visitor(&mut more));
        entered::with_mark(id, |mark| more.replay(mark));
        if slots::holds(id) {
            if let Some(slot) = slots::get(id) {
                slot.extend(&more);
            }
        } else {
            self.spans.with(id, |s| s.values.extend(&more));
        }
    }

    /// Records `event` as an instant, naming the latest mark of its explicit parent `explicit` as its cause.
    pub(crate) fn event(&self, event: &Event<'_>, explicit: Option<NonZeroU64>) {
        let Some(made) = callsites::of(event.metadata()) else {
            count_span_lost();
            return;
        };
        let mut mark = logweaver_marks::instant(made.callsite);
        if !mark.is_on() {
            return;
        }
        if made.callsite.level() <= self.long_up_to {
            mark.long_args();
        }
        let parent = self.parent(explicit, false);
        mark.caused_by(cause(parent));
        event.record(&mut Visitor(&mut *mark));
    }

    /// Enters span `id` on this thread: opens its mark, with its values and its cause.
    pub(crate) fn enter(&self, id: NonZeroU64) {
        if id == UNTRACKED {
            return;
        }
        let entered = if slots::holds(id) {
            let Some((slot, made)) = slots::get(id).and_then(|s| Some((s, callsites::at(s.callsite())?))) else {
                return;
            };
            entered::push(id, made.meta, made.callsite, |mark, enclosing| {
                slot.replay(mark);
                mark.caused_by(MarkId::from_bits(slot.cause()).filter(|c| Some(*c) != enclosing));
                slot.trace.enter(mark);
                if let Some(this) = mark.id() {
                    slot.set_last(packed(Some(this)));
                }
            })
        } else {
            self.spans
                .with(id, |s| {
                    entered::push(id, s.meta, s.callsite, |mark, enclosing| {
                        s.values.replay(mark);
                        mark.caused_by(s.cause.filter(|c| Some(*c) != enclosing));
                        s.trace.enter(mark);
                        if let Some(this) = mark.id() {
                            s.last = Some(this);
                        }
                    })
                })
                .unwrap_or(true)
        };
        if !entered {
            count_span_lost();
        }
    }

    /// Leaves span `id` on this thread: its mark records.
    pub(crate) fn exit(id: NonZeroU64) {
        if id == UNTRACKED {
            return;
        }
        entered::pop(id);
    }

    /// Adds a handle to span `id`.
    pub(crate) fn clone_ref(&self, id: NonZeroU64) {
        if slots::holds(id) {
            if let Some(slot) = slots::get(id) {
                slot.clone_ref();
            }
        } else if id != UNTRACKED {
            self.spans.with(id, |s| s.refs = s.refs.saturating_add(1));
        }
    }

    /// Lets go of one handle to span `id`; `true` when it was the last and its state is freed.
    pub(crate) fn release(&self, id: NonZeroU64) -> bool {
        if slots::holds(id) {
            return slots::get(id).is_some_and(slots::Slot::release);
        }
        id != UNTRACKED && self.spans.release(id)
    }
}
