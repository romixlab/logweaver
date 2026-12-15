//! Queries over logged runs, for people and agents.
//!
//! The answers are compact tables: spans over a duration by call site, errors by kind, what happened around a
//! time, how two runs differ. A command-line tool and an MCP server give agents the same queries.
//!
//! [`join`] reads runs of several processes together: a span's remote parent, the spans that continue it, its links.
//! [`align`] puts the clocks of their hosts on one. [`trace`] reads a trace across them: its tree with the time of
//! each span, its critical path, its time summed per callsite and field.

pub mod align;
pub mod join;
mod sites;
pub mod trace;
