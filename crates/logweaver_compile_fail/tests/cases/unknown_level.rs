//! The level of a span is one of `Level::Error` to `Level::Trace`.

fn main() {
    let _span = logweaver_marks::span!(Level::Loud, "store.read");
}
