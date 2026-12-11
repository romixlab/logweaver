//! The logging macros: `error!` to `trace!`, `span!` and `event!`, wrappers that hand this crate's path to
//! `logweaver_macros`. The crate docs describe their fields and messages.

use crate::FIELDS_MAX;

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
/// opens.
///
/// ```
/// use logweaver_marks::Level;
///
/// let piece = 7_u64;
/// let _read = logweaver_marks::span!(Level::Debug, "store.read", "read {piece}", bytes: u64 = 4096);
/// // ... the read ...
/// ```
#[macro_export]
macro_rules! span {
    ($($arg:tt)*) => {
        $crate::__macros::span!($crate; $($arg)*)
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
