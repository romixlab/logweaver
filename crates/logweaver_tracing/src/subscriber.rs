//! The subscriber: `tracing`'s calls onto the marks of `logweaver_marks`, its span ids the ids of the spans' state.

use std::fmt;

use tracing_core::span::{Attributes, Current, Id, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata, Subscriber};

use crate::entered;
use crate::ids::UNTRACKED;
use crate::recorder::{self, Recorder};

/// Records `tracing`'s spans and events as marks while the filter selects them ([`logweaver_marks::set_filter`]).
///
/// Install it as the default subscriber, globally or for the threads that are traced; a
/// [`logweaver_marks::Drain`] takes what it recorded with the application's own marks.
pub struct MarksSubscriber {
    recorder: Recorder,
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
        recorder::hook_replace();
        Self {
            recorder: Recorder::new(),
        }
    }

    /// Starts a trace at every span with no parent, or continues the one `TRACEPARENT` handed this process.
    ///
    /// The marks of one piece of work then share a trace id, whichever threads run it. Each trace costs its root
    /// span a random id, and each of its marks that is not nested in another one its context in the record.
    #[must_use]
    pub const fn traced(mut self) -> Self {
        self.recorder.roots_traced = true;
        self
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

impl Subscriber for MarksSubscriber {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        recorder::interest(meta)
    }

    fn enabled(&self, meta: &Metadata<'_>) -> bool {
        recorder::enabled(meta)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(recorder::level_hint())
    }

    fn new_span(&self, span: &Attributes<'_>) -> Id {
        let explicit = span.parent().map(Id::into_non_zero_u64);
        Id::from_non_zero_u64(self.recorder.make(span, explicit).unwrap_or(UNTRACKED))
    }

    fn record(&self, span: &Id, values: &Record<'_>) {
        self.recorder.record(span.into_non_zero_u64(), values);
    }

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        self.recorder.event(event, event.parent().map(Id::into_non_zero_u64));
    }

    fn enter(&self, span: &Id) {
        self.recorder.enter(span.into_non_zero_u64());
    }

    fn exit(&self, span: &Id) {
        Recorder::exit(span.into_non_zero_u64());
    }

    fn clone_span(&self, span: &Id) -> Id {
        self.recorder.clone_ref(span.into_non_zero_u64());
        span.clone()
    }

    fn try_close(&self, span: Id) -> bool {
        self.recorder.release(span.into_non_zero_u64())
    }

    fn current_span(&self) -> Current {
        match entered::current() {
            Some((id, meta, _)) => Current::new(Id::from_non_zero_u64(id), meta),
            None => Current::none(),
        }
    }
}
