//! The filter of logweaver's marks served as a WireWeaver resource ([`logweaver_remote_api`]): tools and agents read
//! and replace it from outside the process, and raise it for a while with boosts that end by themselves.
//!
//! # Who may call it
//!
//! The resource opens no socket itself: the listener the application serves it on decides who reaches it. Anyone
//! who reaches it can raise every target to `trace`, by a replace or a boost. The run then holds more data, field
//! values included, except those of fields marked secret. Target budgets (CAP-16) cap its volume per target.
//!
//! Serve it only on a link the application already trusts, such as a local socket or an authenticated connection.
//!
//! # Traces
//!
//! A call that changes the filter is a span at `info`: `remote.set_filter`, `remote.boost` or `remote.end_boost`,
//! target `logweaver_remote`. When the call carries the caller's trace context (`CallContext::trace`), the span
//! continues it: the tool's call and the change it made are one trace.

use exact_units::prefix::Milli;
use exact_units::{Millis, Nanos, Rounding, Seq};
use logweaver_marks::{ActiveBoost, Boost, BoostError, BoostId, Filter, FilterError, FilterOrigin, set_filter_from};
use logweaver_remote_api::{
    BOOSTS_MAX, BoostNumber, BoostRefused, BoostShownOwned, FILTER_TEXT_MAX, FilterRefused, LogFilter, SPAN_NAME_MAX,
};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};
use wire_weaver::prelude::MaxLen;
use wire_weaver_server::{Backend, Connection, Pumps, Serves};

/// The marks' filter of this process behind [`LogFilter`]: a replace, a boost and its early end are recorded as
/// [`FilterOrigin::Remote`].
#[derive(Clone, Copy, Debug, Default)]
pub struct MarksFilter;

impl LogFilter for MarksFilter {
    fn filter(&self, _cx: &CallContext) -> impl Future<Output = Result<FilterTextOwned, Error>> {
        std::future::ready(shown(&logweaver_marks::filter()).map_err(Error::internal))
    }

    fn set_filter(
        &self,
        cx: &CallContext,
        directives: FilterTextOwned,
    ) -> impl Future<Output = Result<FilterTextOwned, CallError<FilterRefused>>> {
        let mut call = logweaver_marks::span!("remote.set_filter");
        call.trace_parent(cx.trace.as_ref());
        std::future::ready(replace(&directives))
    }

    fn boost(
        &self,
        cx: &CallContext,
        directives: FilterTextOwned,
        span: MaxLen<String, SPAN_NAME_MAX>,
        lasting: Millis<u32>,
    ) -> impl Future<Output = Result<BoostNumber, CallError<BoostRefused>>> {
        let mut call = logweaver_marks::span!("remote.boost");
        call.trace_parent(cx.trace.as_ref());
        std::future::ready(start_boost(&directives, &span, lasting).map_err(CallError::Api))
    }

    fn end_boost(&self, cx: &CallContext, boost: BoostNumber) -> impl Future<Output = Result<bool, Error>> {
        let mut call = logweaver_marks::span!("remote.end_boost");
        call.trace_parent(cx.trace.as_ref());
        let ended = BoostId::new(boost.get()).is_some_and(|id| logweaver_marks::end_boost(id, FilterOrigin::Remote));
        std::future::ready(Ok(ended))
    }

    fn boosts(
        &self,
        _cx: &CallContext,
    ) -> impl Future<Output = Result<MaxLen<Vec<BoostShownOwned>, BOOSTS_MAX>, Error>> {
        let now = logweaver_marks::now();
        let shown: Result<Vec<_>, _> = logweaver_marks::boosts().iter().map(|b| boost_shown(b, now)).collect();
        std::future::ready(shown.and_then(MaxLen::new).map_err(Error::internal))
    }
}

/// Puts the boost of `directives` in force for `lasting`, inside the spans named `span` unless it is empty, recorded
/// as [`FilterOrigin::Remote`].
fn start_boost(directives: &str, span: &str, lasting: Millis<u32>) -> Result<BoostNumber, BoostRefused> {
    let filter = Filter::parse(directives).map_err(|error| BoostRefused::Filter(refused(&error)))?;
    let lasting = Millis::new(u64::from(lasting.get()));
    let boost = if span.is_empty() {
        Boost::everywhere(filter, lasting)
    } else {
        Boost::in_spans(span, filter, lasting)
    };
    let id = logweaver_marks::boost_from(boost, FilterOrigin::Remote).map_err(|error| match error {
        BoostError::TooMany => BoostRefused::TooMany,
        BoostError::Lasting => BoostRefused::Lasting,
        BoostError::Span => BoostRefused::Span,
    })?;
    Ok(Seq::new(id.get()))
}

/// `boost` as [`LogFilter::boosts`] shows it at `now`, a time of the marks' clock.
fn boost_shown(boost: &ActiveBoost, now: Nanos<u64>) -> Result<BoostShownOwned, wire_weaver::shrink_wrap::Error> {
    let millis = |span: Nanos<u64>| span.to_saturating::<Milli, u32>(Rounding::Truncate);
    Ok(BoostShownOwned {
        boost: Seq::new(boost.id.get()),
        directives: MaxLen::new(boost.filter.to_string())?,
        span: MaxLen::new(boost.span.as_deref().unwrap_or_default().to_owned())?,
        lasting: millis(boost.until.saturating_sub(boost.since)),
        left: millis(boost.until.saturating_sub(now)),
    })
}

/// Puts the filter of `directives` in force, recorded as [`FilterOrigin::Remote`], and returns its text.
fn replace(directives: &str) -> Result<FilterTextOwned, CallError<FilterRefused>> {
    let filter = Filter::parse(directives).map_err(|error| CallError::Api(refused(&error)))?;
    // A target alone shows as `target=trace`: refused when that does not fit, so that `filter` can show it.
    let text = shown(&filter).map_err(|_too_long| CallError::Api(FilterRefused::TooLong))?;
    set_filter_from(filter, FilterOrigin::Remote);
    Ok(text)
}

/// A filter's text as the API carries it.
type FilterTextOwned = MaxLen<String, FILTER_TEXT_MAX>;

/// The text of `filter`, as [`LogFilter::filter`] answers it.
fn shown(filter: &Filter) -> Result<FilterTextOwned, wire_weaver::shrink_wrap::Error> {
    MaxLen::new(filter.to_string())
}

/// The API's error for a filter the marks refused.
fn refused(error: &FilterError) -> FilterRefused {
    match error {
        FilterError::TooLong | FilterError::Env(_) => FilterRefused::TooLong,
        FilterError::TooMany => FilterRefused::TooMany,
        FilterError::Level(_) => FilterRefused::Level,
        FilterError::Target(_) => FilterRefused::Target,
        FilterError::Unsupported(_) => FilterRefused::Unsupported,
    }
}

/// One connection's server of [`MarksFilter`], every handler generated from the local trait.
pub struct FilterServer {
    service: MarksFilter,
    pumps: Pumps,
}

impl FilterServer {
    /// The server of `connection`: the factory `wire_weaver_server::Server::serve` takes.
    pub fn new(connection: &Connection) -> Self {
        Self {
            service: MarksFilter,
            pumps: connection.pumps.clone(),
        }
    }
}

impl Serves for FilterServer {
    type Service = MarksFilter;
    type Pumps = Pumps;

    fn service(&self) -> &MarksFilter {
        &self.service
    }

    fn pumps(&self) -> &Pumps {
        &self.pumps
    }
}

/// Nothing to send between requests.
impl Backend for FilterServer {}

mod api_impl {
    wire_weaver::ww_codegen!(
        logweaver_remote_api::LogFilterApi for super::FilterServer,
        server = true,
        serve_trait = "logweaver_remote_api::LogFilter",
    );
}

/// What a client checks in link setup: the API, its wire version and hash.
pub fn link_config() -> ww_device::LinkConfig<'static> {
    ww_device::LinkConfig::new(
        logweaver_remote_api::LOG_FILTER_API_FULL_GID,
        logweaver_remote_api::LOG_FILTER_API_WIRE_VERSION,
        api_impl::api_hash(),
        api_impl::image_facts(),
        ww_client_server::COMPACT_VERSION,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_apis_limit_is_the_marks_limit() {
        assert_eq!(FILTER_TEXT_MAX, usize::from(logweaver_marks::FILTER_TEXT_MAX.get()));
        assert_eq!(BOOSTS_MAX, logweaver_marks::BOOSTS_MAX);
    }

    #[test]
    fn a_span_name_the_api_carries_fits_the_marks() {
        let name = "s".repeat(SPAN_NAME_MAX);
        let boost = start_boost("a", &name, Millis::new(1)).unwrap();
        assert!(logweaver_marks::end_boost(
            BoostId::new(boost.get()).unwrap(),
            FilterOrigin::Call
        ));
        let longer = "s".repeat(SPAN_NAME_MAX + 1);
        assert_eq!(start_boost("a", &longer, Millis::new(1)), Err(BoostRefused::Span));
    }
}
