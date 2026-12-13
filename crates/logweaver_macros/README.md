# logweaver_macros

The proc macros behind the logging macros of `logweaver_marks`: `error!` to `trace!`, `span!`, `async_span!`, `end_span!` and `event!`.

Use them through `logweaver_marks` or a crate that re-exports it, never directly. Its `macro_rules!` wrappers pass the crate's path in, so an expansion finds `logweaver_marks` wherever it is re-exported. Each call becomes a `static` callsite and one setter per field, with the arguments encoded and never formatted.

Part of [logweaver](https://github.com/romixlab/logweaver); see its README for the whole picture.
