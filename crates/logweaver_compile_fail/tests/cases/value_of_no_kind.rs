//! A value of a type that fits no kind is refused, even where the field leaves the kind to it.

fn main() {
    let wide = 1_u128;
    logweaver_marks::info!("read {wide}");
}
