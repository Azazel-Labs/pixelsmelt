//! BC7: eight ways of spending 128 bits on RGB or RGBA.
//!
//! [`MODES`] says how each mode lays its bits out, which [`split`](crate::split) uses too.

use super::tables::{ANCHOR2, ANCHOR3, PART2, PART3};

/// How one mode lays out its bits.
#[derive(Clone, Copy)]
pub(crate) struct Mode {
    /// Pairs of endpoints.
    pub subsets: u8,
    /// Bits that say which pixel uses which pair.
    pub partition: u8,
    /// Bits that say which channel trades places with alpha (2), and which indices are color's (1).
    pub rotation: u8,
    pub selector: u8,
    /// Bits of an endpoint's color channels, and of its alpha (0 for none).
    pub color: u8,
    pub alpha: u8,
    /// Whether each endpoint has one more low bit that its channels share, or each pair does.
    pub endpoint_bit: bool,
    pub pair_bit: bool,
    /// Bits of a pixel's index, and of its second one (0 for none).
    pub index: u8,
    pub index2: u8,
}

#[rustfmt::skip]
#[allow(clippy::too_many_arguments, reason = "one row of the table")]
const fn mode(subsets: u8, partition: u8, rotation: u8, selector: u8, color: u8, alpha: u8, endpoint_bit: bool, pair_bit: bool, index: u8, index2: u8) -> Mode {
    Mode { subsets, partition, rotation, selector, color, alpha, endpoint_bit, pair_bit, index, index2 }
}

pub(crate) const MODES: [Mode; 8] = [
    mode(3, 4, 0, 0, 4, 0, true, false, 3, 0),
    mode(2, 6, 0, 0, 6, 0, false, true, 3, 0),
    mode(3, 6, 0, 0, 5, 0, false, false, 2, 0),
    mode(2, 6, 0, 0, 7, 0, true, false, 2, 0),
    mode(1, 0, 2, 1, 5, 6, false, false, 2, 3),
    mode(1, 0, 2, 0, 7, 8, false, false, 2, 2),
    mode(1, 0, 0, 0, 7, 7, true, false, 4, 0),
    mode(2, 6, 0, 0, 5, 5, true, false, 2, 0),
];

impl Mode {
    /// Bits all the indices of a block take. They're its last.
    pub const fn index_bits(self) -> u32 {
        // An anchor in each subset has one bit less, as does the first of the second set.
        let first = 16 * self.index as u32 - self.subsets as u32;
        if self.index2 > 0 {
            first + 16 * self.index2 as u32 - 1
        } else {
            first
        }
    }

    pub const fn channels(self) -> usize {
        if self.alpha > 0 { 4 } else { 3 }
    }
}

const WEIGHTS2: [u16; 4] = [0, 21, 43, 64];
const WEIGHTS3: [u16; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const WEIGHTS4: [u16; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

const fn weights(bits: u8) -> &'static [u16] {
    match bits {
        2 => &WEIGHTS2,
        3 => &WEIGHTS3,
        _ => &WEIGHTS4,
    }
}

/// Which pair of endpoints pixel `i` uses.
#[inline]
pub(super) fn subset_of(subsets: u8, partition: usize, i: usize) -> usize {
    match subsets {
        2 => (PART2[partition] >> i & 1) as usize,
        3 => (PART3[partition] >> (2 * i) & 3) as usize,
        _ => 0,
    }
}

/// The pixel of each subset after the first whose index has one bit less.
#[inline]
pub(super) fn anchors(subsets: u8, partition: usize) -> [usize; 2] {
    match subsets {
        2 => [ANCHOR2[partition] as usize, 16],
        3 => [ANCHOR3[0][partition] as usize, ANCHOR3[1][partition] as usize],
        _ => [16; 2],
    }
}

pub(super) fn decode(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let v = u128::from_le_bytes(*b);
    // One copy of the code for each mode, so that everything the table says is fixed in it.
    match b[0].trailing_zeros() {
        0 => decode_mode::<0>(v, out),
        1 => decode_mode::<1>(v, out),
        2 => decode_mode::<2>(v, out),
        3 => decode_mode::<3>(v, out),
        4 => decode_mode::<4>(v, out),
        5 => decode_mode::<5>(v, out),
        6 => decode_mode::<6>(v, out),
        7 => decode_mode::<7>(v, out),
        // Reserved: Direct3D has it be transparent black.
        _ => *out = [[0; 4]; 16],
    }
}

#[inline(always)]
fn decode_mode<const M: usize>(v: u128, out: &mut [[u8; 4]; 16]) {
    let m = const { MODES[M] };
    let subsets = m.subsets as usize;
    // Everything before the indices fits in the low 101 bits; indices come from the top, in one 64-bit word each.
    let mut at = M as u32 + 1;
    let mut bits = |n: u8| -> u16 {
        let r = (v >> at) as u16 & ((1u32 << n) - 1) as u16;
        at += u32::from(n);
        r
    };
    let partition = bits(m.partition) as usize;
    let rotation = bits(m.rotation);
    let selector = bits(m.selector);
    let mut ends = [[[0u16; 4]; 2]; 3];
    for c in 0..m.channels() {
        let n = if c == 3 { m.alpha } else { m.color };
        for s in &mut ends[..subsets] {
            for e in s {
                e[c] = bits(n);
            }
        }
    }
    let low = m.endpoint_bit || m.pair_bit;
    for s in &mut ends[..subsets] {
        let shared = if m.pair_bit { bits(1) } else { 0 };
        for e in s {
            let p = if m.endpoint_bit { bits(1) } else { shared };
            for c in 0..4 {
                let mut n = if c == 3 { m.alpha } else { m.color };
                if n == 0 {
                    e[c] = 255;
                    continue;
                }
                let mut q = e[c];
                if low {
                    q = q << 1 | p;
                    n += 1;
                }
                // The high bits again below.
                e[c] = q << (8 - n) | q >> (2 * n - 8);
            }
        }
    }
    let total = const { MODES[M].index_bits() };
    let first = 16 * u32::from(m.index) - u32::from(m.subsets);
    let top = v >> (128 - total);
    let mut one = top as u64;
    let mut two = (top >> first) as u64;
    let anchors = anchors(m.subsets, partition);
    let (w1, w2) = (weights(m.index), weights(m.index2.max(2)));
    for (i, o) in out.iter_mut().enumerate() {
        let short = i == 0 || m.subsets > 1 && (i == anchors[0] || i == anchors[1]);
        let n = m.index - u8::from(short);
        let a = w1[(one & ((1 << n) - 1)) as usize];
        one >>= n;
        let (color, alpha) = if m.index2 == 0 {
            (a, a)
        } else {
            let n = m.index2 - u8::from(i == 0);
            let b = w2[(two & ((1 << n) - 1)) as usize];
            two >>= n;
            if selector == 0 { (a, b) } else { (b, a) }
        };
        let [e0, e1] = ends[subset_of(m.subsets, partition, i)];
        let w = [color, color, color, alpha];
        *o = std::array::from_fn(|c| (((64 - w[c]) * e0[c] + w[c] * e1[c] + 32) >> 6) as u8);
        if m.rotation > 0 && rotation > 0 {
            o.swap(rotation as usize - 1, 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_fills_its_block() {
        for (i, m) in MODES.iter().enumerate() {
            let ends = u32::from(m.subsets) * 2 * (3 * u32::from(m.color) + u32::from(m.alpha));
            let low = u32::from(m.subsets) * (2 * u32::from(m.endpoint_bit) + u32::from(m.pair_bit));
            let head = i as u32 + 1 + u32::from(m.partition + m.rotation + m.selector);
            assert_eq!(head + ends + low + m.index_bits(), 128, "mode {i}");
        }
    }
}
