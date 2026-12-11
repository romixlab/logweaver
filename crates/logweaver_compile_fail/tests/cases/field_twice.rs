//! A field is given once.

fn main() {
    logweaver_marks::event!("store.read", bytes = 1_u64, bytes = 2_u64);
}
