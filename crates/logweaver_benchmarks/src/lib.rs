//! Benchmarks of logweaver.
//!
//! The latency of one log call on the calling thread, at the median and the tail, with one and several threads
//! logging, measured as Quill's logger benchmarks do so that the numbers compare with other loggers.
//!
//! The bench `marks` checks the cost limits of `logweaver_marks` (BENCH-1): a mark with marking off, a span with
//! marking on, on one thread and on four at once, and the allocations of a warm frame. It prints a report and fails
//! when a limit is missed: `cargo bench -p logweaver_benchmarks --bench marks`.

pub mod latency;
pub mod report;
pub mod tally;
pub mod workload;
