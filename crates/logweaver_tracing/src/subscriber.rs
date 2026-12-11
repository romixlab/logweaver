//! The subscriber: `tracing`'s calls onto the marks of `logweaver_marks`.

use std::fmt;
use std::sync::Once;

use logweaver_marks::{Level, MarkId};
use tracing_core::span::{Attributes, Current, Id, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata, Subscriber};

use crate::callsites::Made;
use crate::ids::{self, UNTRACKED};
use crate::spans::{Spans, State};
use crate::values::{Kept, Visitor};
use crate::{callsites, count_cause_lost, count_span_lost, entered, slots};

/// Records `tracing`'s spans and events as marks while the filter selects them ([`logweaver_marks::set_filter`]).
///
/// Install it as the default subscriber, globally or for the threads that are traced; a
/// [`logweaver_marks::Drain`] takes what it recorded with the application's own marks.
pub struct MarksSubscriber {
    spans: Spans,
}

impl MarksSubscriber {
    /// A subscriber with no open span.
    ///
    /// The first one made adds a hook to the marks' filter ([`logweaver_marks::on_replace`]) that rebuilds `tracing`'s
    /// interest cache, so that each replace of the filter turns `tracing`'s callsites on or off at once.
    ///
    /// # Panics
    ///
    /// When it is the first one and [`logweaver_marks::HOOKS_MAX`] hooks are added already.
    pub fn new() -> Self {
        static HOOKED: Once = Once::new();
        HOOKED.call_once(|| logweaver_marks::on_replace(tracing_core::callsite::rebuild_interest_cache));
        Self { spans: Spans::new() }
    }
}

impl Default for MarksSubscriber {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for MarksSubscriber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarksSubscriber").finish_non_exhaustive()
    }
}

/// The `tracing` level filter of the marks' level.
fn filter(level: Option<Level>) -> LevelFilter {
    match level {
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

impl MarksSubscriber {
    /// The latest mark of span `id`, for a child that names it as its parent.
    fn last_mark(&self, id: &Id) -> Option<MarkId> {
        let id = id.into_non_zero_u64();
        if slots::holds(id) {
            return MarkId::from_bits(slots::get(id)?.last());
        }
        self.spans.with(id, |s| s.last).flatten()
    }

    /// The parent mark of a new span or event: its explicit parent's latest mark, or the current span's mark.
    fn parent(&self, explicit: Option<&Id>, contextual: bool) -> Option<MarkId> {
        match explicit {
            Some(parent) => self.last_mark(parent),
            None if contextual => entered::current().and_then(|(_, _, mark)| mark),
            None => None,
        }
    }
}

impl MarksSubscriber {
    /// Keeps a new span's state in the locked spans, when the calling thread's slab is full or it has none.
    #[cold]
    fn made_aside(&self, made: Made, cause: Option<MarkId>, values: &Kept) -> Option<std::num::NonZeroU64> {
        let id = ids::next()?;
        let state = State {
            meta: made.meta,
            callsite: made.callsite,
            refs: 1,
            cause,
            last: None,
            values: *values,
        };
        self.spans.insert(id, state).then_some(id)
    }
}

impl Subscriber for MarksSubscriber {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        let selected = logweaver_marks::selects(meta.target(), callsites::level(*meta.level()));
        if selected && callsites::of(meta).is_some() {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        match callsites::cached(meta) {
            Some(made) => made.callsite.is_on(),
            None => logweaver_marks::selects(meta.target(), callsites::level(*meta.level())),
        }
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(filter(logweaver_marks::max_level()))
    }

    // `tracing` makes spans only of callsites its interest cache or `enabled` selected. A span made while a replace
    // turns its callsite off records nothing: each enter's mark checks the callsite again.
    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let Some(made) = callsites::of(span.metadata()) else {
            count_span_lost();
            return Id::from_non_zero_u64(UNTRACKED);
        };
        let kept;
        let values = if span.values().is_empty() {
            &Kept::EMPTY
        } else {
            let mut recorded = Kept::new();
            span.record(&mut Visitor(&mut recorded));
            kept = recorded;
            &kept
        };
        let cause = self.parent(span.parent(), span.is_contextual());
        let id = slots::insert(made.index, packed(cause), values).or_else(|| self.made_aside(made, cause, values));
        Id::from_non_zero_u64(id.unwrap_or_else(|| {
            count_span_lost();
            UNTRACKED
        }))
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        let id = span.into_non_zero_u64();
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

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let Some(made) = callsites::of(event.metadata()) else {
            count_span_lost();
            return;
        };
        let mut mark = logweaver_marks::instant(made.callsite);
        if !mark.is_on() {
            return;
        }
        let parent = self.parent(event.parent(), false);
        mark.caused_by(cause(parent));
        event.record(&mut Visitor(&mut *mark));
    }

    fn enter(&self, span: &Id) {
        let id = span.into_non_zero_u64();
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

    fn exit(&self, span: &Id) {
        let id = span.into_non_zero_u64();
        if id == UNTRACKED {
            return;
        }
        entered::pop(id);
    }

    fn clone_span(&self, span: &Id) -> Id {
        let id = span.into_non_zero_u64();
        if slots::holds(id) {
            if let Some(slot) = slots::get(id) {
                slot.clone_ref();
            }
        } else if id != UNTRACKED {
            self.spans.with(id, |s| s.refs = s.refs.saturating_add(1));
        }
        span.clone()
    }

    fn try_close(&self, span: Id) -> bool {
        let id = span.into_non_zero_u64();
        if slots::holds(id) {
            return slots::get(id).is_some_and(slots::Slot::release);
        }
        id != UNTRACKED && self.spans.release(id)
    }

    fn current_span(&self) -> Current {
        match entered::current() {
            Some((id, meta, _)) => Current::new(Id::from_non_zero_u64(id), meta),
            None => Current::none(),
        }
    }
}
