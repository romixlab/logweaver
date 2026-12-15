//! A thread span ends on the thread that opened it: work that crosses threads is an async span.

fn main() {
    let chunk = logweaver_marks::span!("chunk", decode_ns: u64 = _);
    std::thread::spawn(move || {
        logweaver_marks::end_span!(chunk, decode_ns: u64 = 1_250);
    });
}
