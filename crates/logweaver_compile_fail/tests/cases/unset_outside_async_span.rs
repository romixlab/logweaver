//! A field set later, `= _`, belongs to an async span: a span of one thread has no `end_span!`.

fn main() {
    let _read = logweaver_marks::span!("store.read", outcome: str = _);
}
