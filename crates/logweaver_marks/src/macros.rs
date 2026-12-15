//! The logging macros: `error!` to `trace!`, `span!` and `event!`, wrappers that hand this crate's path to
//! `logweaver_macros`. The crate docs describe their fields and messages.

use crate::callsite::FIELDS_MAX;

const _: () = assert!(FIELDS_MAX == 32, "logweaver_macros refuses a call past 32 fields");

/// Defines a log macro of `level`, `$d` standing for the dollar sign of the macro it defines.
macro_rules! log_macro {
    ($d:tt, $name:ident, $level:ident, $what:literal) => {
        #[doc = concat!("Logs ", $what, ": an instant at [`Level::", stringify!($level), "`](crate::Level) with a message.")]
        ///
        /// `name: "store.read"` before the message names the callsite; its name is the message otherwise. The
        /// message's placeholders and the fields follow the [crate docs](crate#logging-macros).
        ///
        /// ```
        /// let piece = 7_u32;
        #[doc = concat!("logweaver_marks::", stringify!($name), "!(\"read {bytes} bytes of {piece}\", bytes: u64 = 4096);")]
        #[doc = concat!("logweaver_marks::", stringify!($name), "!(name: \"store.read\", \"read {piece}\");")]
        /// ```
        #[macro_export]
        macro_rules! $name {
            ($d($d arg:tt)*) => {
                $d crate::__macros::log!($d crate, $level; $d($d arg)*)
            };
        }
    };
}

log_macro!($, error, Error, "an error");
log_macro!($, warn, Warn, "a warning");
log_macro!($, info, Info, "a step");
log_macro!($, debug, Debug, "detail for debugging");
log_macro!($, trace, Trace, "the finest detail");

/// Opens a span of a callsite declared in place; its value is the [`Span`](crate::Span) guard.
///
/// `span!([Level::X,] "name" [, "message"] [, field]*)`: the level is [`Level::Info`](crate::Level::Info) without
/// one. The message and the fields follow the [crate docs](crate#logging-macros). The field values are set when the span
/// opens. A field whose value is `_` is set later: by [`end_span!`](crate::end_span!), or while the span is open by
/// [`Marker::field`](crate::Marker::field).
///
/// ```
/// use logweaver_marks::Level;
///
/// let piece = 7_u64;
/// let read = logweaver_marks::span!(Level::Debug, "store.read", "read {piece}", bytes: u64 = _);
/// // ... the read ...
/// let bytes = 4096_u64;
/// logweaver_marks::end_span!(read, bytes);
/// ```
#[macro_export]
macro_rules! span {
    ($($arg:tt)*) => {
        $crate::__macros::span!($crate; $($arg)*)
    };
}

/// Opens an async span of a callsite declared in place; its value is the [`AsyncSpan`](crate::AsyncSpan) guard.
///
/// `async_span!([Level::X,] "name" [, "message"] [, field]*)`, as [`span!`](crate::span!) takes them. A field whose
/// value is `_` is set at the end, by [`end_span!`](crate::end_span!). The guard may be held over `.await` and ended
/// on another thread.
///
/// ```
/// let call = logweaver_marks::async_span!("mcp.call", "{tool} was {outcome}", tool = "deploy", outcome: str = _);
/// std::thread::spawn(move || {
///     // ... the answer ...
///     logweaver_marks::end_span!(call, outcome = "approved");
/// });
/// ```
#[macro_export]
macro_rules! async_span {
    ($($arg:tt)*) => {
        $crate::__macros::async_span!($crate; $($arg)*)
    };
}

/// Ends a span with the fields known only then: its outcome, or the sums of its parts.
///
/// `end_span!(span [, field]*)` takes the guard by value: a thread span's [`Span`](crate::Span) or an async span's
/// [`AsyncSpan`](crate::AsyncSpan) ([`EndSpan`](crate::EndSpan)). Each field is one the span declares with the value
/// `_`, found by its name ([`Marker::field`](crate::Marker::field)). The values are computed only while the span is
/// recorded. A thread span ends on its own thread; an async span on any.
///
/// ```
/// let write = logweaver_marks::async_span!("device.write", ok: bool = _, bytes: u64 = _);
/// let bytes = 512_u64;
/// logweaver_marks::end_span!(write, ok = true, bytes);
///
/// let chunk = logweaver_marks::span!("chunk", chunk: u64 = 3, decode_ns: u64 = _, frames: u64 = _);
/// logweaver_marks::end_span!(chunk, decode_ns: u64 = 1_250_000, frames: u64 = 48);
/// ```
#[macro_export]
macro_rules! end_span {
    ($($arg:tt)*) => {
        $crate::__macros::end_span!($crate; $($arg)*)
    };
}

/// Marks an instant of a callsite declared in place.
///
/// `event!([Level::X,] "name" [, "message"] [, field]*)`: the level is [`Level::Info`](crate::Level::Info) without
/// one. The message and the fields follow the [crate docs](crate#logging-macros).
///
/// ```
/// let key = "lane 3";
/// logweaver_marks::event!("cache.hit", key, hits = 3_u64);
/// ```
#[macro_export]
macro_rules! event {
    ($($arg:tt)*) => {
        $crate::__macros::event!($crate; $($arg)*)
    };
}
