//! A value set at a span's end that does not fit its kind is refused at the value.

fn main() {
    let read = logweaver_marks::span!("store.read", bytes: u64 = _);
    logweaver_marks::end_span!(read, bytes: u64 = "4096");
}
