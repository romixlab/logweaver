//! The WireWeaver API of logweaver's remote filter: what a tool or an agent links to read and replace the filter of a
//! process's marks, and to raise it for a while with boosts that end by themselves.
//!
//! The process serves it with `logweaver_remote`; a tool generates its client from [`LogFilterApi`]. The API is on
//! wire line w0, the design line: calls only, no saved data.

use exact_units::{Millis, Seq, units};
use ww_api::prelude::*;

/// Bytes of a filter's text at most, the limit of `logweaver_marks::FILTER_TEXT_MAX`.
/// With what is around it, it fits a message of 16 KiB.
pub const FILTER_TEXT_MAX: usize = 12_288;

/// A filter's text: directives in `RUST_LOG`'s form, such as `info,ww_tape::read=trace`.
pub type FilterText<'i> = MaxLen<&'i str, FILTER_TEXT_MAX>;

/// Bytes of the name of the spans a boost is in force inside, at most, the limit of the marks.
pub const SPAN_NAME_MAX: usize = 256;

/// The name of the spans a boost is in force inside; empty: on every thread.
pub type SpanName<'i> = MaxLen<&'i str, SPAN_NAME_MAX>;

/// Boosts in force at once, at most, the limit of `logweaver_marks::BOOSTS_MAX`.
pub const BOOSTS_MAX: usize = 16;

/// A boost's number in the process: the number of the change that started it, as the run records it.
pub type BoostNumber = Seq<units::Event, u64>;

/// The filter of a process's marks.
#[ww_api_root]
pub trait LogFilterApi {
    /// The filter in force, as directives: the default level first, then the longest target first.
    #[effect(read)]
    fn filter() -> FilterText<'i>;

    /// Puts the filter of `directives` in force and returns it as [`LogFilterApi::filter`] shows it.
    #[effect(edit)]
    fn set_filter(directives: FilterText<'i>) -> Result<FilterText<'i>, FilterRefused>;

    /// Raises the filter by `directives` for `lasting` and returns the boost's number; the filter in force before
    /// comes back by itself at its end. With `span` empty the raise holds on every thread; otherwise inside each span
    /// of that name and its children, on the thread that opened it.
    #[effect(edit)]
    fn boost(directives: FilterText<'i>, span: SpanName<'i>, lasting: Millis<u32>)
    -> Result<BoostNumber, BoostRefused>;

    /// Ends boost `boost` before its time; `false` when it is not in force.
    #[effect(edit)]
    fn end_boost(boost: BoostNumber) -> bool;

    /// The boosts in force, oldest first.
    #[effect(read)]
    fn boosts() -> MaxLen<RefVec<'i, BoostShown<'i>>, BOOSTS_MAX>;
}

/// A boost in force, as [`LogFilterApi::boosts`] shows it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct BoostShown<'i> {
    /// Its number.
    pub boost: BoostNumber,
    /// The raise, as directives.
    pub directives: MaxLen<&'i str, FILTER_TEXT_MAX>,
    /// The name of the spans it is in force inside; empty: on every thread.
    pub span: MaxLen<&'i str, SPAN_NAME_MAX>,
    /// How long it lasts, from its start.
    pub lasting: Millis<u32>,
    /// How long it has left.
    pub left: Millis<u32>,
}

/// Why a boost was refused.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq), ww_repr = u4)]
pub enum BoostRefused {
    /// Its directives were refused.
    Filter(FilterRefused),
    /// [`BOOSTS_MAX`] boosts are in force.
    TooMany,
    /// It lasts no time, or longer than the marks allow: an hour.
    Lasting,
    /// The name of its spans is longer than the marks take.
    Span,
}

ww_api::api_error!(BoostRefused);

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
