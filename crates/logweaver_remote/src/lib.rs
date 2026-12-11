//! The filter of logweaver's marks served as a WireWeaver resource ([`logweaver_remote_api`]): tools and agents read
//! and replace it from outside the process.
//!
//! # Who may call it
//!
//! The resource opens no socket itself: the listener the application serves it on decides who reaches it. Anyone
//! who reaches it can raise every target to `trace`. The run then holds more data, field values included, until
//! redaction (CAP-7) lands. It also holds more volume, until target budgets (CAP-16) land.
//!
//! Serve it only on a link the application already trusts, such as a local socket or an authenticated connection.

use logweaver_marks::{Filter, FilterError, FilterOrigin, set_filter_from};
use logweaver_remote_api::{FILTER_TEXT_MAX, FilterRefused, LogFilter};
use wire_weaver::CallContext;
use wire_weaver::call::{CallError, Error};
use wire_weaver::prelude::MaxLen;
use wire_weaver_server::{Backend, Connection, Pumps, Serves};

/// The marks' filter of this process behind [`LogFilter`]: a replace is recorded as [`FilterOrigin::Remote`].
#[derive(Clone, Copy, Debug, Default)]
pub struct MarksFilter;

impl LogFilter for MarksFilter {
    fn filter(&self, _cx: &CallContext) -> impl Future<Output = Result<FilterTextOwned, Error>> {
        std::future::ready(shown(&logweaver_marks::filter()).map_err(Error::internal))
    }

    fn set_filter(
        &self,
        _cx: &CallContext,
        directives: FilterTextOwned,
    ) -> impl Future<Output = Result<FilterTextOwned, CallError<FilterRefused>>> {
        std::future::ready(replace(&directives))
    }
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
    }
}
