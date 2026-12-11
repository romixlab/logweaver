//! A value that does not fit its declared kind is refused at the value.

fn main() {
    logweaver_marks::info!("read", bytes: u64 = "4096");
}
