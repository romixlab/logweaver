//! A `tracing` layer that records the events and spans of libraries as logweaver records.
//!
//! Libraries such as tokio and hyper report through `tracing`. This layer maps each callsite's metadata to a
//! logweaver callsite definition and its fields to typed arguments, so their records sit beside the application's
//! own on the same timeline.
