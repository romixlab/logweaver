//! Queries over logged runs, for people and agents.
//!
//! The answers are compact tables.
//!
//! [`join`] reads runs of several processes together: a span's remote parent, the spans that continue it, its links.
//! [`align`] puts the clocks of their hosts on one. [`trace`] reads a trace across them: its tree with the time of
//! each span, its critical path, its time summed per callsite and field. [`overview`] sums the runs' time per
//! callsite and thread, finds the spans that took long, groups the errors and warnings, and compares two runs.
//! [`chrome`] writes a trace as Chrome trace event JSON, for Perfetto.

pub mod align;
pub mod chrome;
pub mod join;
pub mod overview;
mod scan;
mod sites;
pub mod trace;
