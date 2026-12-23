//! Integration tests of `logweaver_log`: `log`'s records recorded as marks, drained, and written into a run.
//!
//! The filter, the logger, the callsites and the threads' buffers belong to the process: each test installs the
//! logger and turns marks on itself, and nextest runs each test in a process of its own.

use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_marks::{Callsite, Drain};
use logweaver_testkit::alloc::Counting;

mod filter;
mod privacy;
mod records;
mod run;
mod setup;
mod tracing_route;
mod warm;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Installs the logger as the process's.
#[cfg(test)]
fn install() {
    logweaver_log::init().unwrap();
}

#[cfg(test)]
fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The callsite of `mark`.
#[cfg(test)]
fn callsite(mark: &Kept) -> &'static Callsite {
    logweaver_marks::callsite(mark.callsite).unwrap()
}

/// The marks of the callsite whose message is `message`, in the order handed.
#[cfg(test)]
fn with_message<'a>(sink: &'a Collect, message: &str) -> Vec<&'a Kept> {
    sink.marks.iter().filter(|m| callsite(m).message() == message).collect()
}

/// The value of `mark`'s field named `field`.
#[cfg(test)]
fn arg<'a>(mark: &'a Kept, field: &str) -> Option<&'a Owned> {
    let index = callsite(mark).fields().iter().position(|f| f.name == field)?;
    mark.args
        .iter()
        .find(|(i, _)| usize::from(*i) == index)
        .map(|(_, value)| value)
}
