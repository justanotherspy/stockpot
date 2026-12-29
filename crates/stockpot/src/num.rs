//! The one place a float becomes an integer, or an integer a float.
//!
//! `From` and `TryFrom` have none of these, so each helper here is the `as`
//! conversion itself and holds the allow for it. A float becomes the nearest
//! integer towards zero that the type can hold: one that is too large becomes
//! the type's largest, one that is too small its smallest, and NaN becomes 0.
//! An integer becomes the nearest float.
//!
//! One integer becomes another with `From` or `TryFrom` where it is needed,
//! not here.

/// `value` as a float: the nearest one, where it has more than 53 bits.
// `From` has no `u64` to `f64`, and a size shown to a person needs no more.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

/// `value` as a float: the nearest one, where it has more than 53 bits.
// `From` has no `i64` to `f64`, and minutes in a day are far below 53 bits.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn i64_to_f64(value: i64) -> f64 {
    value as f64
}

/// `value` as a float: the nearest one, where it has more than 53 bits.
// `From` has no `usize` to `f64`, and cells on a screen are far below 53 bits.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn usize_to_f64(value: usize) -> f64 {
    value as f64
}

/// `value` as a small float: the nearest one, where it has more than 24 bits.
// `From` has no `usize` to `f32`, and pixels and a theme's colours are far below 24 bits.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn usize_to_f32(value: usize) -> f32 {
    value as f32
}

/// `value` as a small float: the nearest one, where it has more than 24 bits.
// `From` has no `i32` to `f32`, and pixels of a scene are far below 24 bits.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn i32_to_f32(value: i32) -> f32 {
    value as f32
}

/// The whole part of `value`, from 0 to the largest `usize`. NaN is 0.
// `TryFrom` has no float to integer, and a count of cells may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f64_to_usize(value: f64) -> usize {
    value as usize
}

/// The whole part of `value`, from 0 to the largest `u64`. NaN is 0.
// `TryFrom` has no float to integer, and a count of minutes may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f64_to_u64(value: f64) -> u64 {
    value as u64
}

/// The whole part of `value`, from 0 to the largest `u32`. NaN is 0.
// `TryFrom` has no float to integer, and a count of minutes may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f64_to_u32(value: f64) -> u32 {
    value as u32
}

/// The whole part of `value`, from the smallest `i64` to the largest. NaN is 0.
// `TryFrom` has no float to integer, and a count of minutes may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
pub(crate) const fn f64_to_i64(value: f64) -> i64 {
    value as i64
}

/// The whole part of `value`, from 0 to the largest `usize`. NaN is 0.
// `TryFrom` has no float to integer, and a place in a list may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f32_to_usize(value: f32) -> usize {
    value as usize
}

/// The whole part of `value`, from the smallest `i32` to the largest. NaN is 0.
// `TryFrom` has no float to integer, and a pixel's place may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
pub(crate) const fn f32_to_i32(value: f32) -> i32 {
    value as i32
}

/// The whole part of `value`, from 0 to 65535. NaN is 0.
// `TryFrom` has no float to integer, and a cell's place may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f32_to_u16(value: f32) -> u16 {
    value as u16
}

/// The whole part of `value`, from 0 to 255. NaN is 0.
// `TryFrom` has no float to integer, and a colour's part may stop at the type's ends.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) const fn f32_to_u8(value: f32) -> u8 {
    value as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_becomes_the_nearest_float() {
        assert_eq!(u64_to_f64(0).to_bits(), 0.0_f64.to_bits());
        assert_eq!(u64_to_f64(1536).to_bits(), 1536.0_f64.to_bits());
        assert_eq!(u64_to_f64(u64::MAX).to_bits(), 18_446_744_073_709_551_616.0_f64.to_bits());
        assert_eq!(i64_to_f64(-240).to_bits(), (-240.0_f64).to_bits());
        assert_eq!(i64_to_f64(i64::MIN).to_bits(), (-9_223_372_036_854_775_808.0_f64).to_bits());
        assert_eq!(usize_to_f64(80).to_bits(), 80.0_f64.to_bits());
        assert_eq!(usize_to_f32(7).to_bits(), 7.0_f32.to_bits());
        assert_eq!(usize_to_f32(16_777_217).to_bits(), 16_777_216.0_f32.to_bits());
        assert_eq!(i32_to_f32(-26).to_bits(), (-26.0_f32).to_bits());
        assert_eq!(i32_to_f32(i32::MAX).to_bits(), 2_147_483_648.0_f32.to_bits());
    }

    #[test]
    fn a_float_loses_what_is_after_the_point() {
        assert_eq!(f64_to_usize(12.9), 12);
        assert_eq!(f64_to_u64(134.999), 134);
        assert_eq!(f64_to_u32(99_999.5), 99_999);
        assert_eq!(f64_to_i64(-0.9), 0);
        assert_eq!(f64_to_i64(-2.5), -2);
        assert_eq!(f32_to_usize(6.99), 6);
        assert_eq!(f32_to_i32(-3.7), -3);
        assert_eq!(f32_to_u16(25.5), 25);
        assert_eq!(f32_to_u8(127.0), 127);
    }

    #[test]
    fn a_float_out_of_reach_stops_at_the_ends_of_the_type() {
        assert_eq!(f64_to_usize(-1.0), 0);
        assert_eq!(f64_to_usize(1e300), usize::MAX);
        assert_eq!(f64_to_u64(f64::NEG_INFINITY), 0);
        assert_eq!(f64_to_u64(f64::INFINITY), u64::MAX);
        assert_eq!(f64_to_u32(-5.0), 0);
        assert_eq!(f64_to_u32(1e12), u32::MAX);
        assert_eq!(f64_to_i64(-1e300), i64::MIN);
        assert_eq!(f64_to_i64(1e300), i64::MAX);
        assert_eq!(f32_to_usize(-0.5), 0);
        assert_eq!(f32_to_usize(f32::INFINITY), usize::MAX);
        assert_eq!(f32_to_i32(-1e20), i32::MIN);
        assert_eq!(f32_to_i32(1e20), i32::MAX);
        assert_eq!(f32_to_u16(-1.0), 0);
        assert_eq!(f32_to_u16(70_000.0), u16::MAX);
        assert_eq!(f32_to_u8(-0.4), 0);
        assert_eq!(f32_to_u8(255.6), u8::MAX);
    }

    #[test]
    fn what_is_not_a_number_is_nothing() {
        assert_eq!(f64_to_usize(f64::NAN), 0);
        assert_eq!(f64_to_u64(f64::NAN), 0);
        assert_eq!(f64_to_u32(f64::NAN), 0);
        assert_eq!(f64_to_i64(f64::NAN), 0);
        assert_eq!(f32_to_usize(f32::NAN), 0);
        assert_eq!(f32_to_i32(f32::NAN), 0);
        assert_eq!(f32_to_u16(f32::NAN), 0);
        assert_eq!(f32_to_u8(f32::NAN), 0);
    }
}
