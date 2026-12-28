//! Integration tests of `logweaver_marks`: marks made, drained and handed to a sink.
//!
//! The filter, the callsites and the threads' buffers belong to the process: each test turns marks on itself, and
//! nextest runs each test in a process of its own.

use logweaver_testkit::alloc::Counting;

mod async_span;
mod boost;
mod budget;
mod drain;
mod filter;
mod macros;
mod marks;
mod privacy;
mod since;
mod span_end;
mod trace;
mod warm;

#[global_allocator]
static ALLOCATOR: Counting = Counting;
