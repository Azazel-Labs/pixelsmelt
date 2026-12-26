//! BC6H: half floats, three channels of them.

use super::bc7::{anchors, subset_of};

#[derive(Clone, Copy, Debug)]
struct Mode {
    /// The 2- or 5-bit value at the start of the block.
    value: u8,
    mode_bits: u8,
    /// Endpoints after the first are stored as deltas from it.
    transformed: bool,
    two_regions: bool,
    /// Bits of the first endpoint.
    eb: u8,
    /// Bits of every other endpoint, per channel (equal to `eb` when not transformed).
    db: [u8; 3],
}

impl Mode {
    const fn new(value: u8, transformed: bool, two_regions: bool, eb: u8, db: [u8; 3]) -> Self {
        let mode_bits = if value < 2 { 2 } else { 5 };
        Self {
            value,
            mode_bits,
            transformed,
            two_regions,
            eb,
            db,
        }
    }

    fn regions(self) -> usize {
        if self.two_regions { 2 } else { 1 }
    }
}

/// The 14 modes in D3D order (mode 1 at index 0).
const MODES: [Mode; 14] = [
    Mode::new(0, true, true, 10, [5, 5, 5]),
    Mode::new(1, true, true, 7, [6, 6, 6]),
    Mode::new(2, true, true, 11, [5, 4, 4]),
    Mode::new(6, true, true, 11, [4, 5, 4]),
    Mode::new(10, true, true, 11, [4, 4, 5]),
    Mode::new(14, true, true, 9, [5, 5, 5]),
    Mode::new(18, true, true, 8, [6, 5, 5]),
    Mode::new(22, true, true, 8, [5, 6, 5]),
    Mode::new(26, true, true, 8, [5, 5, 6]),
    Mode::new(30, false, true, 6, [6, 6, 6]),
    Mode::new(3, false, false, 10, [10, 10, 10]),
    Mode::new(7, true, false, 11, [9, 9, 9]),
    Mode::new(11, true, false, 12, [8, 8, 8]),
    Mode::new(15, true, false, 16, [4, 4, 4]),
];

/// Index into [`MODES`] of the mode whose bits open `raw`, or `None` for the four reserved values.
fn mode_index(raw: u128) -> Option<usize> {
    let v = if raw & 2 == 0 { raw & 3 } else { raw & 31 } as u8;
    MODES.iter().position(|m| m.value == v)
}

/// Where each header bit after the mode bits goes, per mode in [`MODES`] order: `field << 4 | bit`
/// with `field = 3 * endpoint + channel`, endpoints w, x, y, z (subset 0's pair, then subset 1's)
/// and channels R, G, B.
#[rustfmt::skip]
const LAYOUT: [&[u8]; 14] = [
    // mode 1 (mode value 0)
    &[
        116, 132, 180, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37,
        38, 39, 40, 41, 48, 49, 50, 51, 52, 164, 112, 113, 114, 115, 64, 65, 66, 67, 68, 176, 160, 161, 162, 163, 80,
        81, 82, 83, 84, 177, 128, 129, 130, 131, 96, 97, 98, 99, 100, 178, 144, 145, 146, 147, 148, 179,
    ],
    // mode 2 (mode value 1)
    &[
        117, 164, 165, 0, 1, 2, 3, 4, 5, 6, 176, 177, 132, 16, 17, 18, 19, 20, 21, 22, 133, 178, 116, 32, 33, 34, 35,
        36, 37, 38, 179, 181, 180, 48, 49, 50, 51, 52, 53, 112, 113, 114, 115, 64, 65, 66, 67, 68, 69, 160, 161, 162,
        163, 80, 81, 82, 83, 84, 85, 128, 129, 130, 131, 96, 97, 98, 99, 100, 101, 144, 145, 146, 147, 148, 149,
    ],
    // mode 3 (mode value 2)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 52, 10, 112, 113, 114, 115, 64, 65, 66, 67, 26, 176, 160, 161, 162, 163, 80, 81, 82, 83, 42,
        177, 128, 129, 130, 131, 96, 97, 98, 99, 100, 178, 144, 145, 146, 147, 148, 179,
    ],
    // mode 4 (mode value 6)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 10, 164, 112, 113, 114, 115, 64, 65, 66, 67, 68, 26, 160, 161, 162, 163, 80, 81, 82, 83, 42,
        177, 128, 129, 130, 131, 96, 97, 98, 99, 176, 178, 144, 145, 146, 147, 116, 179,
    ],
    // mode 5 (mode value 10)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 10, 132, 112, 113, 114, 115, 64, 65, 66, 67, 26, 176, 160, 161, 162, 163, 80, 81, 82, 83, 84,
        42, 128, 129, 130, 131, 96, 97, 98, 99, 177, 178, 144, 145, 146, 147, 180, 179,
    ],
    // mode 6 (mode value 14)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 132, 16, 17, 18, 19, 20, 21, 22, 23, 24, 116, 32, 33, 34, 35, 36, 37, 38, 39, 40,
        180, 48, 49, 50, 51, 52, 164, 112, 113, 114, 115, 64, 65, 66, 67, 68, 176, 160, 161, 162, 163, 80, 81, 82,
        83, 84, 177, 128, 129, 130, 131, 96, 97, 98, 99, 100, 178, 144, 145, 146, 147, 148, 179,
    ],
    // mode 7 (mode value 18)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 164, 132, 16, 17, 18, 19, 20, 21, 22, 23, 178, 116, 32, 33, 34, 35, 36, 37, 38, 39,
        179, 180, 48, 49, 50, 51, 52, 53, 112, 113, 114, 115, 64, 65, 66, 67, 68, 176, 160, 161, 162, 163, 80, 81,
        82, 83, 84, 177, 128, 129, 130, 131, 96, 97, 98, 99, 100, 101, 144, 145, 146, 147, 148, 149,
    ],
    // mode 8 (mode value 22)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 176, 132, 16, 17, 18, 19, 20, 21, 22, 23, 117, 116, 32, 33, 34, 35, 36, 37, 38, 39,
        165, 180, 48, 49, 50, 51, 52, 164, 112, 113, 114, 115, 64, 65, 66, 67, 68, 69, 160, 161, 162, 163, 80, 81,
        82, 83, 84, 177, 128, 129, 130, 131, 96, 97, 98, 99, 100, 178, 144, 145, 146, 147, 148, 179,
    ],
    // mode 9 (mode value 26)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 177, 132, 16, 17, 18, 19, 20, 21, 22, 23, 133, 116, 32, 33, 34, 35, 36, 37, 38, 39,
        181, 180, 48, 49, 50, 51, 52, 164, 112, 113, 114, 115, 64, 65, 66, 67, 68, 176, 160, 161, 162, 163, 80, 81,
        82, 83, 84, 85, 128, 129, 130, 131, 96, 97, 98, 99, 100, 178, 144, 145, 146, 147, 148, 179,
    ],
    // mode 10 (mode value 30)
    &[
        0, 1, 2, 3, 4, 5, 164, 176, 177, 132, 16, 17, 18, 19, 20, 21, 117, 133, 178, 116, 32, 33, 34, 35, 36, 37,
        165, 179, 181, 180, 48, 49, 50, 51, 52, 53, 112, 113, 114, 115, 64, 65, 66, 67, 68, 69, 160, 161, 162, 163,
        80, 81, 82, 83, 84, 85, 128, 129, 130, 131, 96, 97, 98, 99, 100, 101, 144, 145, 146, 147, 148, 149,
    ],
    // mode 11 (mode value 3)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 80, 81, 82, 83, 84, 85, 86,
        87, 88, 89,
    ],
    // mode 12 (mode value 7)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 52, 53, 54, 55, 56, 10, 64, 65, 66, 67, 68, 69, 70, 71, 72, 26, 80, 81, 82, 83, 84, 85, 86,
        87, 88, 42,
    ],
    // mode 13 (mode value 11)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 52, 53, 54, 55, 11, 10, 64, 65, 66, 67, 68, 69, 70, 71, 27, 26, 80, 81, 82, 83, 84, 85, 86,
        87, 43, 42,
    ],
    // mode 14 (mode value 15)
    &[
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41,
        48, 49, 50, 51, 15, 14, 13, 12, 11, 10, 64, 65, 66, 67, 31, 30, 29, 28, 27, 26, 80, 81, 82, 83, 47, 46, 45,
        44, 43, 42,
    ],
];

const W3: [i32; 8] = [0, 9, 18, 27, 37, 46, 55, 64];
const W4: [i32; 16] = [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64];

/// A run of header bits: `len` bits of field `field` from bit `bit` up, stored consecutively.
#[derive(Clone, Copy)]
struct Run {
    field: u8,
    bit: u8,
    len: u8,
}

/// [`LAYOUT`] as runs, per mode: the runs and their count.
const RUNS: [([Run; 40], usize); 14] = {
    let mut out = [(
        [Run {
            field: 0,
            bit: 0,
            len: 0,
        }; 40],
        0,
    ); 14];
    let mut mi = 0;
    while mi < 14 {
        let l = LAYOUT[mi];
        let mut n = 0;
        let mut i = 0;
        while i < l.len() {
            let (f, b) = (l[i] >> 4, l[i] & 15);
            let mut len = 1;
            while i + len < l.len() && l[i + len] >> 4 == f && (l[i + len] & 15) as usize == b as usize + len {
                len += 1;
            }
            out[mi].0[n] = Run {
                field: f,
                bit: b,
                len: len as u8,
            };
            n += 1;
            i += len;
        }
        out[mi].1 = n;
        mi += 1;
    }
    out
};

/// [`RUNS`] in one place for runtime indexing (a `const` would be copied per use).
static RUNS_STATIC: [([Run; 40], usize); 14] = RUNS;

fn sign_extend(v: i32, bits: u8) -> i32 {
    let s = 32 - u32::from(bits);
    (v << s) >> s
}

/// An endpoint on the 16-bit scale that colors are mixed on.
fn unquantize(v: i32, bits: u8, signed: bool) -> i32 {
    if signed {
        if bits >= 16 {
            return v;
        }
        let size = v.abs();
        let u = if size == 0 {
            0
        } else if size >= (1 << (bits - 1)) - 1 {
            0x7fff
        } else {
            ((size << 15) + 0x4000) >> (bits - 1)
        };
        if v < 0 { -u } else { u }
    } else if bits >= 15 || v == 0 {
        v
    } else if v == (1 << bits) - 1 {
        0xffff
    } else {
        ((v << 16) + 0x8000) >> bits
    }
}

/// A mixed value as the bits of a half float.
fn finish(v: i32, signed: bool) -> u16 {
    if !signed {
        ((v * 31) >> 6) as u16
    } else if v < 0 {
        (((-v * 31) >> 5) as u16) | 0x8000
    } else {
        ((v * 31) >> 5) as u16
    }
}

/// The pixels of a block, as the bytes of half floats. Those of a reserved mode are zero, as Direct3D has them.
pub(super) fn decode(b: &[u8; 16], signed: bool, out: &mut [[u8; 6]; 16]) {
    let v = u128::from_le_bytes(*b);
    let Some(index) = mode_index(v) else {
        *out = [[0; 6]; 16];
        return;
    };
    let m = MODES[index];
    let mut fields = [[0u16; 3]; 4];
    let mut at = u32::from(m.mode_bits);
    let (runs, n) = &RUNS_STATIC[index];
    for r in &runs[..*n] {
        let f = usize::from(r.field);
        fields[f / 3][f % 3] |= (((v >> at) as u16) & ((1 << r.len) - 1)) << r.bit;
        at += u32::from(r.len);
    }
    let partition = if m.two_regions { (v >> at) as usize & 31 } else { 0 };
    let subsets = m.regions() as u8;

    let mut ends = [[[0i32; 3]; 2]; 2];
    for c in 0..3 {
        let first = i32::from(fields[0][c]);
        let first = if signed { sign_extend(first, m.eb) } else { first };
        for k in 0..2 * m.regions() {
            let mut e = first;
            if k > 0 {
                e = i32::from(fields[k][c]);
                if signed || m.transformed {
                    e = sign_extend(e, m.db[c]);
                }
                if m.transformed {
                    e = (e + first) & ((1 << m.eb) - 1);
                    if signed {
                        e = sign_extend(e, m.eb);
                    }
                }
            }
            ends[k / 2][k % 2][c] = unquantize(e, m.eb, signed);
        }
    }

    // The indices are the top bits: 3 each with two regions and 4 with one, less one for each region.
    let (bits, total, weights): (u32, u32, &[i32]) = if m.two_regions { (3, 46, &W3) } else { (4, 63, &W4) };
    let mut indices = (v >> (128 - total)) as u64;
    let anchor = anchors(subsets, partition)[0];
    for (i, o) in out.iter_mut().enumerate() {
        let n = bits - u32::from(i == 0 || i == anchor);
        let w = weights[(indices & ((1 << n) - 1)) as usize];
        indices >>= n;
        let [a, b] = ends[subset_of(subsets, partition, i)];
        for (o, (a, b)) in o.as_chunks_mut::<2>().0.iter_mut().zip(a.into_iter().zip(b)) {
            *o = finish((a * (64 - w) + b * w + 32) >> 6, signed).to_ne_bytes();
        }
    }
}
