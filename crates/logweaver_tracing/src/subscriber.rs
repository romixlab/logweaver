//! The subscriber: `tracing`'s calls onto the marks of `logweaver_marks`.

use std::fmt;

use logweaver_marks::{Level, MarkId};
use tracing_core::span::{Attributes, Current, Id, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata, Subscriber};

use crate::entered::{self, Entry};
use crate::ids::{self, UNTRACKED};
use crate::spans::{Spans, State};
use crate::values::{Kept, Visitor};
use crate::{callsites, count_span_lost};

/// Records `tracing`'s spans and events as marks while marks are on ([`crate::set_level`]).
///
/// Install it as the default subscriber, globally or for the threads that are traced; a
/// [`logweaver_marks::Drain`] takes what it recorded with the application's own marks.
pub struct MarksSubscriber {
    spans: Spans,
}

impl MarksSubscriber {
    /// A subscriber with no open span.
    pub fn new() -> Self {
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

/// The cause a mark names: its parent's mark, unless that mark encloses it on this thread, where depth says it.
fn cause(parent: Option<MarkId>) -> Option<MarkId> {
    let enclosing = entered::current().and_then(|(_, _, mark)| mark);
    parent.filter(|p| Some(*p) != enclosing)
}

impl MarksSubscriber {
    /// The latest mark of span `id`, for a child that names it as its parent.
    fn last_mark(&self, id: &Id) -> Option<MarkId> {
        self.spans.with(id.into_non_zero_u64(), |s| s.last).flatten()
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

impl Subscriber for MarksSubscriber {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        if callsites::on(meta) && callsites::of(meta).is_some() {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        callsites::on(meta)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(filter(logweaver_marks::level()))
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let meta = span.metadata();
        let tracked = callsites::on(meta)
            .then(|| callsites::of(meta))
            .flatten()
            .zip(ids::next());
        let Some((callsite, id)) = tracked else {
            if callsites::on(meta) {
                count_span_lost();
            }
            return Id::from_non_zero_u64(UNTRACKED);
        };
        let mut values = Kept::new();
        span.record(&mut Visitor(&mut values));
        let state = State {
            meta,
            callsite,
            refs: 1,
            cause: self.parent(span.parent(), span.is_contextual()),
            last: None,
            values,
        };
        if self.spans.insert(id, state) {
            Id::from_non_zero_u64(id)
        } else {
            count_span_lost();
            Id::from_non_zero_u64(UNTRACKED)
        }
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
        self.spans.with(id, |s| s.values.extend(&more));
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let Some(callsite) = callsites::of(event.metadata()) else {
            count_span_lost();
            return;
        };
        let mut mark = logweaver_marks::instant(callsite);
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
        if !entered::room() {
            count_span_lost();
            return;
        }
        let enclosing = entered::current().and_then(|(_, _, mark)| mark);
        let opened = self.spans.with(id, |s| {
            let mut mark = logweaver_marks::span(s.callsite);
            s.values.replay(&mut mark);
            mark.caused_by(s.cause.filter(|c| Some(*c) != enclosing));
            if let Some(this) = mark.id() {
                s.last = Some(this);
            }
            (s.meta, mark)
        });
        let Some((meta, mark)) = opened else { return };
        // While the thread is torn down the stack is gone: the mark records at once, as a span of no length.
        entered::push(Entry { id, meta, mark });
    }

    fn exit(&self, span: &Id) {
        let id = span.into_non_zero_u64();
        if id == UNTRACKED {
            return;
        }
        drop(entered::pop(id));
    }

    fn clone_span(&self, span: &Id) -> Id {
        let id = span.into_non_zero_u64();
        if id != UNTRACKED {
            self.spans.with(id, |s| s.refs = s.refs.saturating_add(1));
        }
        span.clone()
    }

    fn try_close(&self, span: Id) -> bool {
        let id = span.into_non_zero_u64();
        id != UNTRACKED && self.spans.release(id)
    }

    fn current_span(&self) -> Current {
        match entered::current() {
            Some((id, meta, _)) => Current::new(Id::from_non_zero_u64(id), meta),
            None => Current::none(),
        }
    }
}
