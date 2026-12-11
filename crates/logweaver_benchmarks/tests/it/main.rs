//! Integration tests of `logweaver_benchmarks`: the records of a measurement, counted and judged.
//!
//! The filter and the threads' buffers belong to the process: nextest runs each test in a process of its own. The
//! modules are `cfg(test)`, so their helpers may unwrap as the tests do.

#[cfg(test)]
mod records;
