//! The contract of logweaver.
//!
//! Every party that writes or reads logweaver records links this crate: the capture crates, the collector, the
//! query crate and viewers. It holds the saved types only: callsite definitions (level, target, place, message and
//! the types of its fields), the record that refers to a callsite, levels, and the trace ids a span carries across
//! processes. It does no I/O and builds without `std`, for `wasm32-unknown-unknown` and bare-metal targets.
#![no_std]

mod level;
pub use level::Level;
