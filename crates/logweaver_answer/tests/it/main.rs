//! Integration tests of `logweaver_answer`: the types written and read back, and their evolution.
//!
//! The modules are `cfg(test)`, so their helpers may unwrap as the tests do.

#[cfg(test)]
mod evolution;
#[cfg(test)]
mod wire;
