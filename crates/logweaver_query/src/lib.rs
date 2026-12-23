//! Queries over logged runs, for people and agents.
//!
//! The answers are compact tables.
//!
//! [`join`] reads runs of several processes together: a span's remote parent, the spans that continue it, its links.
//! [`align`] puts the clocks of their hosts on one. [`trace`] reads a trace across them: its tree with the time of
//! each span, its critical path, its time summed per callsite and field. [`overview`] sums the runs' time per
//! callsite and thread, finds the spans that took long, groups the errors and warnings, and compares two runs.
//! [`chrome`] writes a trace as Chrome trace event JSON, for Perfetto.
//!
//! # Questions
//!
//! [`ask`](mod@ask) answers a [`Question`](logweaver_answer::Question) from the [`source`]s of a PC: the programs'
//! runs ([`runs`]), found by [`find`](mod@find), and the systemd journal ([`journal`]). [`merge`](mod@merge) puts the
//! answers of several PCs together, and [`rounds`] asks them again for what the first answers led to. The parts of an answer have a module each: [`why`], [`changes`], [`beside`],
//! [`history`], [`quiet`], [`slow`] and [`ends`].

pub mod align;
pub mod ask;
pub mod beside;
pub mod changes;
pub mod chrome;
pub mod ends;
#[cfg(feature = "fakes")]
pub mod fakes;
pub mod filter;
pub mod find;
pub mod fold;
pub mod history;
pub mod join;
pub mod journal;
pub mod merge;
mod opens;
pub mod overview;
pub mod quiet;
pub mod rounds;
pub mod runs;
mod scan;
mod sites;
pub mod slow;
pub mod source;
pub mod trace;
pub mod why;
