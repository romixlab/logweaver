//! Tests only: a fixed clock, fake sinks and run builders for logweaver's tests.
//!
//! [`alloc::Counting`] is a global allocator that counts each thread's allocations: a test of a warm path installs
//! it and checks that a stretch of work allocated nothing.

pub mod alloc;
