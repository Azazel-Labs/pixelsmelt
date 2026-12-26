//! BC1 to BC5: two endpoint colors or values, and an index a pixel into the steps between them.

/// A 565 color as 8-bit RGB, opaque.
#[inline]
fn rgb565(c: u16) -> [u8; 4] {
    let (r, g, b) = (c >> 11, (c >> 5) & 63, c & 31);
    [
        (r << 3 | r >> 2) as u8,
        (g << 2 | g >> 4) as u8,
        (b << 3 | b >> 2) as u8,
        255,
    ]
}

/// `(a * x + b * y) / (x + y)`, rounded, which Direct3D says is right and GPUs come closest to.
#[inline]
fn mix(a: [u8; 4], b: [u8; 4], x: u16, y: u16) -> [u8; 4] {
    let n = x + y;
    std::array::from_fn(|c| ((x * u16::from(a[c]) + y * u16::from(b[c]) + n / 2) / n) as u8)
}

/// The four colors of a BC1 block. `holes` is whether its first color being no larger than its second means three
/// colors and a hole; in BC2 and BC3 it doesn't.
#[inline]
fn colors(b: [u8; 8], holes: bool) -> ([[u8; 4]; 4], u32) {
    let (c0, c1) = (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]));
    let (a, z) = (rgb565(c0), rgb565(c1));
    let palette = if c0 > c1 || !holes {
        [a, z, mix(a, z, 2, 1), mix(a, z, 1, 2)]
    } else {
        [a, z, mix(a, z, 1, 1), [0; 4]]
    };
    (palette, u32::from_le_bytes([b[4], b[5], b[6], b[7]]))
}

#[inline]
pub(super) fn bc1(b: &[u8; 8], out: &mut [[u8; 4]; 16]) {
    let (palette, bits) = colors(*b, true);
    for (i, o) in out.iter_mut().enumerate() {
        *o = palette[(bits >> (2 * i) & 3) as usize];
    }
}

/// The two halves of a 16-byte block.
#[inline]
fn halves(b: &[u8; 16]) -> ([u8; 8], [u8; 8]) {
    let (a, z) = b.as_chunks::<8>().0.split_at(1);
    (a[0], z[0])
}

#[inline]
fn color_of_bc3(b: [u8; 8], out: &mut [[u8; 4]; 16]) {
    let (palette, bits) = colors(b, false);
    for (i, o) in out.iter_mut().enumerate() {
        *o = palette[(bits >> (2 * i) & 3) as usize];
    }
}

#[inline]
pub(super) fn bc2(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let (alpha, color) = halves(b);
    color_of_bc3(color, out);
    let alpha = u64::from_le_bytes(alpha);
    for (i, o) in out.iter_mut().enumerate() {
        o[3] = (alpha >> (4 * i) & 15) as u8 * 17;
    }
}

#[inline]
pub(super) fn bc3(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let (alpha, color) = halves(b);
    color_of_bc3(color, out);
    for (o, a) in out.iter_mut().zip(channel(alpha)) {
        o[3] = a;
    }
}

/// The 16 values of a BC4 block.
#[inline]
fn channel(b: [u8; 8]) -> [u8; 16] {
    let (e0, e1) = (u16::from(b[0]), u16::from(b[1]));
    let mut p = [b[0], b[1], 0, 0, 0, 0, 0, 255];
    if e0 > e1 {
        for (k, p) in (1..7).zip(&mut p[2..]) {
            *p = (((7 - k) * e0 + k * e1 + 3) / 7) as u8;
        }
    } else {
        for (k, p) in (1..5).zip(&mut p[2..]) {
            *p = (((5 - k) * e0 + k * e1 + 2) / 5) as u8;
        }
    }
    let bits = u64::from_le_bytes(b) >> 16;
    std::array::from_fn(|i| p[(bits >> (3 * i) & 7) as usize])
}

/// The 16 values of a signed BC4 block, -127 to 127.
#[inline]
fn channel_signed(b: [u8; 8]) -> [u8; 16] {
    // -128 is -1 too, as -127 is.
    let e = [b[0], b[1]].map(|e| i16::from(e.cast_signed()).max(-127));
    let mut p = [e[0], e[1], 0, 0, 0, 0, -127, 127];
    // Which way it is goes by the values as stored.
    if b[0].cast_signed() > b[1].cast_signed() {
        for (k, p) in (1..7).zip(&mut p[2..]) {
            *p = ((7 - k) * e[0] + k * e[1] + 3).div_euclid(7);
        }
    } else {
        for (k, p) in (1..5).zip(&mut p[2..]) {
            *p = ((5 - k) * e[0] + k * e[1] + 2).div_euclid(5);
        }
    }
    let bits = u64::from_le_bytes(b) >> 16;
    std::array::from_fn(|i| (p[(bits >> (3 * i) & 7) as usize] as i8).cast_unsigned())
}

#[inline]
pub(super) fn bc4(b: &[u8; 8], out: &mut [[u8; 1]; 16]) {
    *out = channel(*b).map(|v| [v]);
}

#[inline]
pub(super) fn bc4s(b: &[u8; 8], out: &mut [[u8; 1]; 16]) {
    *out = channel_signed(*b).map(|v| [v]);
}

#[inline]
pub(super) fn bc5(b: &[u8; 16], out: &mut [[u8; 2]; 16]) {
    let (r, g) = halves(b);
    let (r, g) = (channel(r), channel(g));
    *out = std::array::from_fn(|i| [r[i], g[i]]);
}

#[inline]
pub(super) fn bc5s(b: &[u8; 16], out: &mut [[u8; 2]; 16]) {
    let (r, g) = halves(b);
    let (r, g) = (channel_signed(r), channel_signed(g));
    *out = std::array::from_fn(|i| [r[i], g[i]]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_colors_and_a_hole() {
        // White is no larger than white: index 2 is between, 3 is a hole.
        let mut out = [[9; 4]; 16];
        bc1(&[0xFF, 0xFF, 0xFF, 0xFF, 0b1110_0100, 0, 0, 0], &mut out);
        assert_eq!(out[..4], [[255; 4], [255; 4], [255; 4], [0; 4]]);
        // In BC2 the same colors have no hole.
        let mut b = [0xFF; 16];
        b[12..].copy_from_slice(&[0b1110_0100, 0, 0, 0]);
        b[0] = 0x80;
        bc2(&b, &mut out);
        assert_eq!(out[..4], [[255, 255, 255, 0], [255, 255, 255, 136], [255; 4], [255; 4]]);
    }

    #[test]
    fn signed_values_reach_both_ends() {
        // -128 and 127, six values, then the literal ends.
        let bits = (7u64 << 3 | 6) << 16;
        let mut b = bits.to_le_bytes();
        (b[0], b[1]) = (0x80, 0x7F);
        let v = channel_signed(b).map(u8::cast_signed);
        assert_eq!(v[..3], [-127, 127, -127]);
    }
}
