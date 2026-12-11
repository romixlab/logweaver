//! A call has at most FIELDS_MAX (32) fields.

fn main() {
    logweaver_marks::event!(
        "many", f0 = 0_u8, f1 = 0_u8, f2 = 0_u8, f3 = 0_u8, f4 = 0_u8, f5 = 0_u8, f6 = 0_u8, f7 = 0_u8, f8 = 0_u8,
        f9 = 0_u8, f10 = 0_u8, f11 = 0_u8, f12 = 0_u8, f13 = 0_u8, f14 = 0_u8, f15 = 0_u8, f16 = 0_u8, f17 = 0_u8,
        f18 = 0_u8, f19 = 0_u8, f20 = 0_u8, f21 = 0_u8, f22 = 0_u8, f23 = 0_u8, f24 = 0_u8, f25 = 0_u8, f26 = 0_u8,
        f27 = 0_u8, f28 = 0_u8, f29 = 0_u8, f30 = 0_u8, f31 = 0_u8, f32 = 0_u8
    );
}
