//! `end_span!` ends an async span; a span of one thread ends when its guard drops.

fn main() {
    let read = logweaver_marks::span!("store.read");
    logweaver_marks::end_span!(read, outcome = "done");
}
