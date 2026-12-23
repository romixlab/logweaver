//! The word after a field's kind says who may see its values; `hidden` is none of the three.

fn main() {
    logweaver_marks::info!("read", label: str hidden = "a");
}
