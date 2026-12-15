//! Queries over logged runs, for people and agents.
//!
//! The answers are compact tables: spans over a duration by call site, errors by kind, what happened around a
//! time, how two runs differ. A command-line tool and an MCP server give agents the same queries.
//!
//! [`join`] reads runs of several processes together: a span's remote parent, the spans that continue it, its links.

pub mod join;
