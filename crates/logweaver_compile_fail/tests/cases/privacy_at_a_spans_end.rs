//! The span's declaration says who may see a field's values, not its end.

fn main() {
    let call = logweaver_marks::span!("call", token: str secret = _);
    logweaver_marks::end_span!(call, token: str secret = "a");
}
