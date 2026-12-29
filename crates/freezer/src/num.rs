//! The one place an integer becomes a float.

/// `value` as a float: the nearest one, where it has more than 53 bits.
// `From` has no `u64` to `f64`, and a size shown with one decimal needs no more than the nearest.
#[allow(clippy::as_conversions, clippy::cast_precision_loss)]
pub(crate) const fn u64_to_f64(value: u64) -> f64 {
    value as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_becomes_the_nearest_float() {
        assert_eq!(u64_to_f64(0).to_bits(), 0.0_f64.to_bits());
        assert_eq!(u64_to_f64(1536).to_bits(), 1536.0_f64.to_bits());
        assert_eq!(u64_to_f64(u64::MAX).to_bits(), 18_446_744_073_709_551_616.0_f64.to_bits());
    }
}
