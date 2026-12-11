//! Tests only: a fixed clock, fake sinks and run builders for logweaver's tests.
//!
//! [`alloc::Counting`] is a global allocator that counts each thread's allocations: a test of a warm path installs
//! it and checks that a stretch of work allocated nothing.
//!
//! [`run`] makes runs of an eventfull store in memory that write the same bytes each time.

pub mod alloc;
pub mod run;
