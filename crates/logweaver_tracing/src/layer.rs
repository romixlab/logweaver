//! The layer: `tracing`'s calls onto marks inside a `tracing_subscriber` stack, its span ids the Registry's.

use std::fmt;
use std::marker::PhantomData;

use logweaver_marks::Level;
use tracing_core::span::{Attributes, Id, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Filtered;
use tracing_subscriber::layer::{Context, Filter};
use tracing_subscriber::registry::LookupSpan;

use crate::count_span_lost;
use crate::recorder::{self, Recorder};
use crate::tracked::Tracked;

/// The layer of the marks behind a filter of its own, so the other layers see what their filters select: what
/// [`layer_own_filter`] gives.
pub type OwnFiltered<S> = Filtered<MarksLayer, MarksFilter, S>;

/// A layer that records `tracing`'s spans and events as marks, beside the other layers of a Registry.
///
/// Stack it on a `tracing_subscriber::Registry` with [`layer`], beside `fmt` or any other layer:
///
/// ```
/// use logweaver_marks::{Filter, Level};
/// use tracing_subscriber::layer::SubscriberExt;
///
/// let subscriber = tracing_subscriber::registry().with(logweaver_tracing::layer());
/// tracing::subscriber::set_global_default(subscriber)?;
/// logweaver_marks::set_filter(Filter::up_to(Level::Debug));
/// tracing::info_span!("read", piece = 7_u64).in_scope(|| tracing::debug!(bytes = 4096_u64, "read a piece"));
/// # Ok::<(), tracing::subscriber::SetGlobalDefaultError>(())
/// ```
///
/// The marks' filter is the stack's global filter: the layer answers `register_callsite`, `enabled` and
/// `max_level_hint` from it, so a span or event it does not select reaches no layer. [`layer_own_filter`] puts it
/// behind [`MarksFilter`] instead, which leaves the other layers their own filters at a higher cost.
///
/// A span's state sits where [`crate::MarksSubscriber`] keeps it. The layer finds it in a table of its own, by the
/// Registry's id of the span, rather than in the span's extensions: a warm span allocates nothing. A stack holds one
/// such layer: a second one records the same spans and events again.
pub struct MarksLayer {
    recorder: Recorder,
    /// The id of each recorded span's state, by the Registry's id of the span.
    spans: Tracked,
}

/// The marks' filter as a filter of [`MarksLayer`] alone: the other layers of the stack see what their own filters
/// select.
///
/// It selects `tracing`'s callsites by target and level as [`crate::MarksSubscriber`] does, and its level hint
/// follows the marks' filter. Each [`logweaver_marks::set_filter`] rebuilds `tracing`'s interest cache.
pub struct MarksFilter {
    _made_by_layer: PhantomData<()>,
}

impl MarksLayer {
    /// A layer with no span recorded; adds the hook that rebuilds `tracing`'s interest cache.
    fn new() -> Self {
        recorder::hook_replace();
        Self {
            recorder: Recorder::new(),
            spans: Tracked::new(),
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

    /// Events at `level` and above hold up to [`logweaver_marks::ARGS_WIDE_MAX`] bytes of fields and message.
    ///
    /// Without it only warnings and errors do, and another event keeps [`logweaver_marks::ARGS_MAX`] bytes: the fields
    /// past them are lost and counted. An event that needs the room takes a lock and the heap, so give it a level of
    /// which there are few. Spans keep what they kept.
    #[must_use]
    pub const fn long_events(mut self, level: Level) -> Self {
        self.recorder.long_up_to = level;
        self
    }

    /// The layer behind a filter of its own, as [`layer_own_filter`] gives it.
    pub fn own_filter<S>(self) -> OwnFiltered<S>
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        self.with_filter(MarksFilter {
            _made_by_layer: PhantomData,
        })
    }
}

/// The layer of the marks, whose filter is the stack's global filter: the fastest form over a Registry.
///
/// Every layer of the stack sees only what the marks' filter selects: `fmt` prints the spans and events recorded,
/// and nothing else. A span costs a Registry's span and the marks' own work: about 90 ns on 1 thread, net of the
/// clock, against BENCH-1's limit of 100 ns.
///
/// The first one made adds a hook to the marks' filter ([`logweaver_marks::on_replace`]) that rebuilds `tracing`'s
/// interest cache and level hint, so that each replace of the filter and each start and end of a boost turns
/// `tracing`'s callsites on or off at once, in every layer.
///
/// # Panics
///
/// When it is the first one, no [`crate::MarksSubscriber`] was made before, and [`logweaver_marks::HOOKS_MAX`]
/// hooks are added already.
pub fn layer() -> MarksLayer {
    MarksLayer::new()
}

/// The layer of the marks behind a per-layer filter of its own ([`MarksFilter`]), for a stack whose other layers
/// keep their own filters.
///
/// `fmt` then prints what its own filter selects, whatever the marks' filter selects. `tracing`'s per-layer filters
/// cost each span about twice the Registry's own: this form takes about 40 ns more a span than [`layer`], and has no
/// cost limit.
///
/// # Panics
///
/// As [`layer`].
pub fn layer_own_filter<S>() -> OwnFiltered<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    MarksLayer::new().own_filter()
}

impl fmt::Debug for MarksLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarksLayer").finish_non_exhaustive()
    }
}

impl fmt::Debug for MarksFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarksFilter").finish_non_exhaustive()
    }
}

// Behind `MarksFilter`, `Filtered` ignores the interest of `register_callsite` and asks `enabled` only of what the
// filter selected, so the two answer alike.
impl<S> Layer<S> for MarksLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        recorder::interest(meta)
    }

    fn enabled(&self, meta: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        recorder::enabled(meta)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(recorder::level_hint())
    }

    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, _ctx: Context<'_, S>) {
        let explicit = attrs.parent().and_then(|parent| self.spans.get(parent.into_u64()));
        let Some(state) = self.recorder.make(attrs, explicit) else {
            return;
        };
        if !self.spans.insert(id.into_u64(), state) {
            self.recorder.release(state);
            count_span_lost();
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, _ctx: Context<'_, S>) {
        if let Some(state) = self.spans.get(id.into_u64()) {
            self.recorder.record(state, values);
        }
    }

    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let explicit = event.parent().and_then(|parent| self.spans.get(parent.into_u64()));
        self.recorder.event(event, explicit);
    }

    fn on_enter(&self, id: &Id, _ctx: Context<'_, S>) {
        if let Some(state) = self.spans.get(id.into_u64()) {
            self.recorder.enter(state);
        }
    }

    fn on_exit(&self, id: &Id, _ctx: Context<'_, S>) {
        if let Some(state) = self.spans.get(id.into_u64()) {
            Recorder::exit(state);
        }
    }

    // The Registry counts the span's handles and calls this once, at the last.
    fn on_close(&self, id: Id, _ctx: Context<'_, S>) {
        if let Some(state) = self.spans.remove(id.into_u64()) {
            self.recorder.release(state);
        }
    }
}

impl<S> Filter<S> for MarksFilter {
    fn enabled(&self, meta: &Metadata<'_>, _cx: &Context<'_, S>) -> bool {
        recorder::enabled(meta)
    }

    fn callsite_enabled(&self, meta: &'static Metadata<'static>) -> Interest {
        recorder::interest(meta)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(recorder::level_hint())
    }
}
