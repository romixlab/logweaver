//! A field set later, `= _`, belongs to a span: an instant is recorded at once and has no end to set it at.

fn main() {
    logweaver_marks::info!("read", outcome: str = _);
}
