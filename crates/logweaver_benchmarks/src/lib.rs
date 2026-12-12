//! Benchmarks of logweaver.
//!
//! The latency of one log call on the calling thread, at the median and the tail, with one and several threads
//! logging, measured as Quill's logger benchmarks do so that the numbers compare with other loggers.
//!
//! The bench `marks` checks the cost limits of `logweaver_marks` (BENCH-1): a mark with marking off, a span with
//! marking on, on one thread and on four at once, Quill's message through `info!`, a frame's share of 1/60 s, and the allocations of a warm frame. It prints a report and fails
//! when a limit is missed: `cargo bench -p logweaver_benchmarks --bench marks`.
//!
//! The bench `tracing` checks the same limits for `logweaver_tracing`: an `info_span!` entered and closed with the
//! subscriber off, and on one thread and on four at once: `cargo bench -p logweaver_benchmarks --bench tracing`.
//!
//! The bench `log` measures `log::info!` through `logweaver_log`, formatted and with key-values, next to `info!` and
//! `tracing`'s `info!` on the subscriber, all in one process: `cargo bench -p logweaver_benchmarks --bench log`.

pub mod latency;
pub mod report;
pub mod tally;
pub mod workload;
