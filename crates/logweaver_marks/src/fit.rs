//! Values of the macros' fields: which Rust types fit which kind of field, and how each is written.

use crate::mark::Marker;

/// The kinds of field a macro declares, as types: `name: u64 = value` takes a value that fits [`kind::U64`].
///
/// Each is a type of no value, a parameter of [`FieldValue`] only. [`kind::Any`] is a field whose kind the macro call
/// leaves to its value: the argument's own tag says which it is.
pub mod kind {
    /// A field of `u64`: unsigned integers up to 64 bits.
    #[derive(Debug)]
    pub enum U64 {}
    /// A field of `i64`: signed integers up to 64 bits.
    #[derive(Debug)]
    pub enum I64 {}
    /// A field of `f64`: `f32` and `f64`.
    #[derive(Debug)]
    pub enum F64 {}
    /// A field of `bool`.
    #[derive(Debug)]
    pub enum Bool {}
    /// A field of `str`: `str` and `String`.
    #[derive(Debug)]
    pub enum Str {}
    /// A field of `bytes`: `[u8]`, `[u8; N]` and `Vec<u8>`.
    #[derive(Debug)]
    pub enum Bytes {}
    /// A field of any kind: every type that fits one of the others.
    #[derive(Debug)]
    pub enum Any {}
}

/// A value that fits a field of kind `K`: it writes itself into a mark as that kind.
///
/// The macros call it for each field while the mark is recorded. An application's own type (an id, a newtype)
/// implements it for the kinds it fits, [`kind::Any`] among them.
///
/// ```
/// use logweaver_marks::{FieldValue, Marker, kind};
///
/// struct Piece(u32);
///
/// impl FieldValue<kind::U64> for Piece {
///     fn set(&self, marker: &mut Marker, field: u8) {
///         marker.u64(field, u64::from(self.0));
///     }
/// }
///
/// impl FieldValue<kind::Any> for Piece {
///     fn set(&self, marker: &mut Marker, field: u8) {
///         FieldValue::<kind::U64>::set(self, marker, field);
///     }
/// }
///
/// let piece = Piece(7);
/// logweaver_marks::info!("read {piece}");
/// logweaver_marks::info!("read {piece}", piece: u64);
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not fit a field of kind `{K}`",
    label = "this value",
    note = "a field holds u64, i64, f64, bool, str or bytes, as `logweaver_marks::kind` lists them",
    note = "convert the value, declare another kind (`name: str = value`), or implement `FieldValue` for its type"
)]
pub trait FieldValue<K> {
    /// Writes the value into `marker` as field `field`.
    fn set(&self, marker: &mut Marker, field: u8);
}

impl<K, T: FieldValue<K> + ?Sized> FieldValue<K> for &T {
    #[inline]
    fn set(&self, marker: &mut Marker, field: u8) {
        T::set(self, marker, field);
    }
}

/// Implements [`FieldValue`] of `$kind` and of [`kind::Any`] for each type, through `$setter` after `$into`.
macro_rules! fits {
    ($kind:ident, $setter:ident, |$v:ident| $into:expr, $($ty:ty),+) => {$(
        impl FieldValue<kind::$kind> for $ty {
            #[inline]
            fn set(&self, marker: &mut Marker, field: u8) {
                let $v = self;
                marker.$setter(field, $into);
            }
        }

        impl FieldValue<kind::Any> for $ty {
            #[inline]
            fn set(&self, marker: &mut Marker, field: u8) {
                FieldValue::<kind::$kind>::set(self, marker, field);
            }
        }
    )+};
}

fits!(U64, u64, |v| u64::from(*v), u8, u16, u32);
fits!(U64, u64, |v| *v, u64);
fits!(I64, i64, |v| i64::from(*v), i8, i16, i32);
fits!(I64, i64, |v| *v, i64);
fits!(U64, u64, |v| usize_wide(*v), usize);
fits!(I64, i64, |v| isize_wide(*v), isize);
fits!(F64, f64, |v| f64::from(*v), f32);
fits!(F64, f64, |v| *v, f64);
fits!(Bool, bool, |v| *v, bool);
fits!(Str, str, |v| v, str, String);
fits!(Bytes, bytes, |v| v, [u8], Vec<u8>);

impl<const N: usize> FieldValue<kind::Bytes> for [u8; N] {
    #[inline]
    fn set(&self, marker: &mut Marker, field: u8) {
        marker.bytes(field, self);
    }
}

impl<const N: usize> FieldValue<kind::Any> for [u8; N] {
    #[inline]
    fn set(&self, marker: &mut Marker, field: u8) {
        marker.bytes(field, self);
    }
}

const _: () = assert!(usize::BITS <= u64::BITS, "a usize widens to 64 bits without loss");

/// `v` widened to 64 bits, which holds every `usize` (asserted above).
#[expect(
    clippy::as_conversions,
    reason = "a usize widens to u64 without loss, asserted above"
)]
const fn usize_wide(v: usize) -> u64 {
    v as u64
}

/// `v` widened to 64 bits, which holds every `isize` (asserted above).
#[expect(
    clippy::as_conversions,
    reason = "an isize widens to i64 without loss, asserted above"
)]
const fn isize_wide(v: isize) -> i64 {
    v as i64
}
