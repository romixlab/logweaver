//! `end_span!` ends the guard of `span!` or `async_span!`, taken by value: a borrowed guard is refused.

fn main() {
    let mut read = logweaver_marks::span!("store.read", bytes: u64 = _);
    logweaver_marks::end_span!(&mut read, bytes: u64 = 4096);
}
