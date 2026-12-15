//! Integration tests of `logweaver_query`: runs written by child processes, read together.
//!
//! The modules are `cfg(test)`, so their helpers may unwrap as the tests do.

#[cfg(test)]
mod join;
