//! A placeholder names a field; it has no format, as the record is put together when read.

fn main() {
    let bytes = 4096_u64;
    logweaver_marks::info!("read {bytes:?}");
}
