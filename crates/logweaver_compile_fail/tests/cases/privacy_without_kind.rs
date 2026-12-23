//! A field names its kind before it says who may see its values.

fn main() {
    logweaver_marks::info!("read", label: secret = "a");
}
