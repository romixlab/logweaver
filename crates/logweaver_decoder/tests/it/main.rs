//! Integration tests of `logweaver_decoder`: runs written by the writer, their marks named by the decoder made for each.
//!
//! The callsites and their numbers belong to the process: nextest runs each test in a process of its own. The
//! modules are `cfg(test)`, so their helpers may unwrap as the tests do.

use logweaver_testkit::alloc::Counting;

#[cfg(test)]
mod async_spans;
#[cfg(test)]
mod own;
#[cfg(test)]
mod runs;
#[cfg(test)]
mod two_runs;

/// Counts each thread's allocations: the warm frames of a decoder allocate nothing.
#[global_allocator]
static ALLOCATOR: Counting = Counting;
