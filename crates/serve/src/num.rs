//! Whole numbers to floats and back: the one place a cast is written.
//!
//! Neither direction has a `From` or a `TryFrom`, and what a cast does at the
//! edges is what the callers go by, so each is a function that says it.

/// `value` without its fraction, as an `i64`.
///
/// A value past either end of `i64` is that end, and NaN is zero.
// A float has no `TryFrom` into an integer: the cast is the conversion, and it saturates.
#[allow(clippy::as_conversions, clippy::cast_possible_truncation)]
#[must_use]
pub(crate) const fn f64_to_i64(value: f64) -> i64 {
    value as i64
}

/// `value` as an `f64`.
///
/// Exact up to 2^53 either way, and the nearest float past that.
// An `i64` has no `From` into `f64`: the cast is the conversion, and it rounds past 2^53.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
#[must_use]
pub(crate) const fn i64_to_f64(value: i64) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_float_loses_its_fraction_and_stops_at_the_ends() {
        assert_eq!(f64_to_i64(1_710_567_900.0), 1_710_567_900);
        assert_eq!(f64_to_i64(-1.0), -1);
        assert_eq!(f64_to_i64(41.9), 41);
        assert_eq!(f64_to_i64(-41.9), -41);
        assert_eq!(f64_to_i64(f64::NAN), 0);
        assert_eq!(f64_to_i64(f64::INFINITY), i64::MAX);
        assert_eq!(f64_to_i64(f64::NEG_INFINITY), i64::MIN);
        assert_eq!(f64_to_i64(1e300), i64::MAX);
    }

    #[test]
    fn a_whole_number_is_the_same_float() {
        assert_eq!(i64_to_f64(0), 0.0);
        assert_eq!(i64_to_f64(240), 240.0);
        assert_eq!(i64_to_f64(-60), -60.0);
        assert_eq!(i64_to_f64(i64::MIN), -9_223_372_036_854_775_808.0);
        assert_eq!(i64_to_f64(i64::MAX), 9_223_372_036_854_775_808.0);
    }
}
