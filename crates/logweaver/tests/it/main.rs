//! The writer's tests: what a written run holds, as a reader sees it.
//!
//! The level, the callsites and the threads' buffers of the marks belong to the process: nextest runs each test in a
//! process of its own. The modules are `cfg(test)`, so their helpers may unwrap as the tests do.

#[cfg(test)]
mod async_spans;
#[cfg(test)]
mod boosts;
#[cfg(test)]
mod carriers;
#[cfg(test)]
mod common;
#[cfg(test)]
mod contract;
#[cfg(test)]
mod crash;
#[cfg(test)]
mod cut;
#[cfg(test)]
mod echo;
#[cfg(test)]
mod example;
#[cfg(test)]
mod files;
#[cfg(test)]
mod filters;
#[cfg(test)]
mod lanes;
#[cfg(test)]
mod losses;
#[cfg(test)]
mod peers;
#[cfg(test)]
mod pieces;
#[cfg(test)]
mod places;
#[cfg(test)]
mod privacy;
#[cfg(test)]
mod project;
#[cfg(test)]
mod repeats;
#[cfg(test)]
#[cfg(unix)]
mod rolls;
#[cfg(test)]
mod sample;
#[cfg(test)]
mod setup;
#[cfg(test)]
mod span_end;
#[cfg(test)]
mod store;
#[cfg(test)]
mod trace;
