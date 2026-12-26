//! Half floats, and the small floats packed three to a word.
#![allow(dead_code, reason = "which of these are used depends on the features")]

/// A half float as a float. Exact.
#[inline]
pub(crate) fn to_f32(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let rest = u32::from(h & 0x7FFF);
    if rest >= 0x7C00 {
        // Infinity, or not a number.
        return f32::from_bits(sign | 0x7F80_0000 | (rest & 0x3FF) << 13);
    }
    // The exponent and mantissa where a float has them, 112 too low an exponent, which a multiplication by 2^112 puts
    // right for the smallest values too.
    f32::from_bits(sign | rest << 13) * f32::from_bits(0x7780_0000)
}

/// The half float nearest a float, the even one of two as near. Larger ones than it can hold are infinite.
#[inline]
pub(crate) fn from_f32(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    let size = bits & 0x7FFF_FFFF;
    if size >= 0x7F80_0000 {
        return sign | 0x7C00 | if size > 0x7F80_0000 { 0x200 } else { 0 };
    }
    if size >= 0x4780_0000 {
        return sign | 0x7C00;
    }
    if size < 0x3880_0000 {
        // Below the smallest normal half: adding a half drops the bits it hasn't room for, rounding as floats do.
        let v = f32::from_bits(size) + 0.5;
        return sign | (v.to_bits() - 0x3F00_0000) as u16;
    }
    let rounded = size + 0x0FFF + (size >> 13 & 1);
    sign | ((rounded >> 13) - (112 << 10)) as u16
}

/// A float without a sign, `mantissa` bits long and a 5-bit exponent above it, as in 11-11-10 pixels.
pub(crate) fn small(v: u32, mantissa: u32) -> f32 {
    to_f32(((v & ((1 << (mantissa + 5)) - 1)) << (10 - mantissa)) as u16)
}

/// The red, green and blue of a word with 9 bits of each and an exponent they share.
pub(crate) fn shared(v: u32) -> [f32; 3] {
    // 2^(e - 15 - 9).
    let scale = f32::from_bits(((v >> 27) + 127 - 24) << 23);
    [v & 0x1FF, v >> 9 & 0x1FF, v >> 18 & 0x1FF].map(|c| c as f32 * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_half_float_survives() {
        for h in 0..=u16::MAX {
            let f = to_f32(h);
            if f.is_nan() {
                assert!(to_f32(from_f32(f)).is_nan());
            } else {
                assert_eq!(from_f32(f), h);
            }
        }
        assert_eq!(to_f32(0x3C00), 1.0);
        assert_eq!(to_f32(1), 2f32.powi(-24));
        assert_eq!(to_f32(0x7BFF), 65504.0);
    }

    #[test]
    fn floats_go_to_the_nearest_half() {
        let step = 2f32.powi(-10);
        assert_eq!(from_f32(1.0 + step / 2.0), 0x3C00);
        assert_eq!(from_f32(1.0 + step * 1.5), 0x3C02);
        assert_eq!(from_f32(1.0 + step * 0.51), 0x3C01);
        assert_eq!(from_f32(65519.0), 0x7BFF);
        assert_eq!(from_f32(65520.0), 0x7C00);
        assert_eq!(from_f32(-1e9), 0xFC00);
        assert_eq!(from_f32(1e-9), 0);
        assert_eq!(from_f32(-0.0), 0x8000);
    }

    #[test]
    fn packed_floats() {
        assert_eq!(small(15 << 6, 6), 1.0);
        assert_eq!(small(15 << 5 | 16, 5), 1.5);
        // 256 * 2^(16 - 24) = 1.
        assert_eq!(shared(16 << 27 | 256 << 18 | 128 << 9), [0.0, 0.5, 1.0]);
    }
}
