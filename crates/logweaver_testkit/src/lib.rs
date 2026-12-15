//! Tests only: a fixed clock, fake sinks and run builders for logweaver's tests.
//!
//! [`alloc::Counting`] is a global allocator that counts each thread's allocations: a test of a warm path installs
//! it and checks that a stretch of work allocated nothing.
//!
//! [`run`] makes runs of an eventfull store in memory that write the same bytes each time.
//!
//! [`file`](mod@file) reads a run of a project file back after its writer ended.
//!
//! [`keyed`] reads the values in force on a run's keyed state tracks.
//!
//! [`evolution`] checks the saved types of a crate against its API snapshots.
//!
//! [`out`] is an output for an echo: it keeps what it is given, holds each write until the test opens it, or refuses.
//!
//! [`library`] logs through the `log` facade from a crate of its own, as an application's dependencies do.

pub mod alloc;
pub mod evolution;
pub mod file;
pub mod keyed;
pub mod library;
pub mod out;
pub mod run;
