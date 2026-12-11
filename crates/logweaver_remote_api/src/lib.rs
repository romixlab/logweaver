//! The WireWeaver API of logweaver's remote filter: what a tool or an agent links to read and replace the filter of a
//! process's marks.
//!
//! The process serves it with `logweaver_remote`; a tool generates its client from [`LogFilterApi`]. The API is on
//! wire line w0, the design line: calls only, no saved data.

use ww_api::prelude::*;

/// Bytes of a filter's text at most, the limit of `logweaver_marks::FILTER_TEXT_MAX`.
pub const FILTER_TEXT_MAX: usize = 4096;

/// A filter's text: directives in `RUST_LOG`'s form, such as `info,ww_tape::read=trace`.
pub type FilterText<'i> = MaxLen<&'i str, FILTER_TEXT_MAX>;

/// The filter of a process's marks.
#[ww_api_root]
pub trait LogFilterApi {
    /// The filter in force, as directives: the default level first, then the longest target first.
    #[effect(read)]
    fn filter() -> FilterText<'i>;

    /// Puts the filter of `directives` in force and returns it as [`LogFilterApi::filter`] shows it.
    #[effect(edit)]
    fn set_filter(directives: FilterText<'i>) -> Result<FilterText<'i>, FilterRefused>;
}

/// Why a filter's text was refused.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum FilterRefused {
    /// It is longer than [`FILTER_TEXT_MAX`].
    TooLong,
    /// It holds more directives than the process takes.
    TooMany,
    /// A directive's level is not `off`, `error`, `warn`, `info`, `debug` or `trace`.
    Level,
    /// A directive has no target before its `=`.
    Target,
    /// A directive is a span or regular-expression filter of `RUST_LOG`, which the filter does not hold.
    Unsupported,
}

ww_api::api_error!(FilterRefused);

/// `LogFilter`, the API as an async Rust trait, and `LogFilterDyn` for trait objects.
mod local {
    wire_weaver::ww_codegen!(crate::LogFilterApi, local_trait = "LogFilter");
}
pub use local::*;
