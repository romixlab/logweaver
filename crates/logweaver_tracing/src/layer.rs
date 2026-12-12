//! The layer: `tracing`'s calls onto marks inside a `tracing_subscriber` stack, its span ids the Registry's.

use std::fmt;
use std::marker::PhantomData;

use tracing_core::span::{Attributes, Id, Record};
use tracing_core::{Event, Interest, LevelFilter, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Filtered;
use tracing_subscriber::layer::{Context, Filter};
use tracing_subscriber::registry::LookupSpan;

use crate::count_span_lost;
use crate::recorder::{self, Recorder};
use crate::tracked::Tracked;

/// The layer of the marks over a Registry, filtered by the marks' filter: what [`layer`] gives.
pub type Marks<S> = Filtered<MarksLayer, MarksFilter, S>;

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

/// The layer of the marks, filtered by the marks' filter alone, for a stack over a Registry.
///
/// The first one made adds a hook to the marks' filter ([`logweaver_marks::on_replace`]) that rebuilds `tracing`'s
/// interest cache, so that each replace of the filter turns `tracing`'s callsites on or off at once.
///
/// # Panics
///
/// When it is the first one, no [`crate::MarksSubscriber`] was made before, and [`logweaver_marks::HOOKS_MAX`]
/// hooks are added already.
pub fn layer<S>() -> Marks<S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    recorder::hook_replace();
    let layer = MarksLayer {
        recorder: Recorder::new(),
        spans: Tracked::new(),
    };
    layer.with_filter(MarksFilter {
        _made_by_layer: PhantomData,
    })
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

impl<S> Layer<S> for MarksLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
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
