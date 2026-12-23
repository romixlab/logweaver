//! Integration tests of `logweaver_tracing`: `tracing`'s spans and events recorded as marks and drained.
//!
//! The filter, the default subscriber, the callsites and the threads' buffers belong to the process: each test
//! installs the subscriber or the layer and turns marks on itself, and nextest runs each test in a process of its own.

use logweaver_marks::Drain;
use logweaver_marks::fakes::{Collect, Kept, Owned};
use logweaver_testkit::alloc::Counting;
use logweaver_tracing::MarksSubscriber;

mod events;
mod filter;
mod layer;
mod privacy;
mod setup;
mod spans;
mod threads;
mod traces;
mod warm;

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Installs the subscriber as the process's default.
#[cfg(test)]
fn install() {
    tracing::subscriber::set_global_default(MarksSubscriber::new()).unwrap();
}

#[cfg(test)]
fn drained() -> Collect {
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    sink
}

/// The name of `mark`'s callsite.
#[cfg(test)]
fn name(mark: &Kept) -> &'static str {
    logweaver_marks::callsite(mark.callsite).unwrap().name()
}

/// The marks of the callsite named `name`, in the order handed.
#[cfg(test)]
fn named<'a>(sink: &'a Collect, name: &'static str) -> Vec<&'a Kept> {
    sink.marks.iter().filter(|m| self::name(m) == name).collect()
}

/// The value of `mark`'s field named `field`, the last one set.
#[cfg(test)]
fn arg<'a>(mark: &'a Kept, field: &str) -> Option<&'a Owned> {
    let fields = logweaver_marks::callsite(mark.callsite).unwrap().fields();
    let index = fields.iter().position(|f| f.name == field)?;
    mark.args
        .iter()
        .rev()
        .find(|(i, _)| usize::from(*i) == index)
        .map(|(_, value)| value)
}

/// The text of a value; `None` for any other kind.
#[cfg(test)]
fn text(value: Option<&Owned>) -> Option<&str> {
    match value? {
        Owned::Str(text) => Some(text),
        _ => None,
    }
}
