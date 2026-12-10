//! Typed, crash-safe logging for Rust applications.
//!
//! An application logs through the macros of this crate. Each record is a call site's id, a time and the encoded
//! arguments, written to a buffer of the calling thread. The buffers go to a run of a `ww_tape` store, either in the
//! application's own process or through a shared-memory ring to a collector that survives the application's crash.
