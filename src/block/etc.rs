//! ETC1, ETC2 and EAC. Pixels inside a block go down before across, unlike every other format's.

/// ETC1's brightness steps: index 0 adds the first, 1 the second, 2 and 3 take them away.
const MODIFIERS: [[i32; 2]; 8] = [
    [2, 8],
    [5, 17],
    [9, 29],
    [13, 42],
    [18, 60],
    [24, 80],
    [33, 106],
    [47, 183],
];

/// How far apart the colors of T and H blocks are.
const DISTANCES: [i32; 8] = [3, 6, 11, 16, 23, 32, 41, 64];

/// EAC's steps.
const TABLES: [[i32; 8]; 16] = [
    [-3, -6, -9, -15, 2, 5, 8, 14],
    [-3, -7, -10, -13, 2, 6, 9, 12],
    [-2, -5, -8, -13, 1, 4, 7, 12],
    [-2, -4, -6, -13, 1, 3, 5, 12],
    [-3, -6, -8, -12, 2, 5, 7, 11],
    [-3, -7, -9, -11, 2, 6, 8, 10],
    [-4, -7, -8, -11, 3, 6, 7, 10],
    [-3, -5, -8, -11, 2, 4, 7, 10],
    [-2, -6, -8, -10, 1, 5, 7, 9],
    [-2, -5, -8, -10, 1, 4, 7, 9],
    [-2, -4, -8, -10, 1, 3, 7, 9],
    [-2, -5, -7, -10, 1, 4, 6, 9],
    [-3, -4, -7, -10, 2, 3, 6, 9],
    [-1, -2, -3, -10, 0, 1, 2, 9],
    [-4, -6, -8, -9, 3, 5, 7, 8],
    [-3, -5, -7, -9, 2, 4, 6, 8],
];

type Rgb = [i32; 3];

fn ext4(x: i32) -> i32 {
    x * 17
}

fn ext5(x: i32) -> i32 {
    (x << 3) | (x >> 2)
}

fn ext6(x: i32) -> i32 {
    (x << 2) | (x >> 4)
}

fn ext7(x: i32) -> i32 {
    (x << 1) | (x >> 6)
}

/// Where pixel `p`, counted down before across, is in rows.
#[inline(always)]
fn in_rows(p: usize) -> usize {
    (p & 3) * 4 + (p >> 2)
}

#[inline(always)]
fn clamped(c: Rgb) -> [u8; 3] {
    c.map(|v| v.clamp(0, 255) as u8)
}

/// What the first half of a block says.
enum Head {
    /// The colors each half of the block picks from, and whether the halves are one over the other.
    Colors([[Rgb; 4]; 2], bool),
    /// The colors at the top left, one block right of it and one block down.
    Plane(Rgb, Rgb, Rgb),
}

/// Reads the head of a block. `differential` is whether the two halves' colors are told as one and a difference, and
/// `punch` whether that's a block with holes, whose first color then has no step of its own.
fn head(hi: u32, lo: u32, differential: bool, punch: bool) -> Head {
    let field = |shift: u32, bits: u32| (hi >> shift & ((1 << bits) - 1)) as i32;
    let etc1 = |c1: Rgb, c2: Rgb| {
        let half = |c: Rgb, table: i32| {
            let [a, b] = MODIFIERS[table as usize];
            [if punch { 0 } else { a }, b, -a, -b].map(|m| c.map(|v| v + m))
        };
        Head::Colors([half(c1, field(5, 3)), half(c2, field(2, 3))], hi & 1 != 0)
    };
    if !differential {
        return etc1(
            [28, 20, 12].map(|s| ext4(field(s, 4))),
            [24, 16, 8].map(|s| ext4(field(s, 4))),
        );
    }
    let base = [27, 19, 11].map(|s| field(s, 5));
    // Three signed bits.
    let delta = [24, 16, 8].map(|s| (field(s, 3) ^ 4) - 4);
    let sum: Rgb = std::array::from_fn(|c| base[c] + delta[c]);
    // A sum that's no color says the block is of another kind.
    let Some(over) = sum.iter().position(|v| !(0..32).contains(v)) else {
        return etc1(base.map(ext5), sum.map(ext5));
    };
    match over {
        // T: one color apart from three in a line.
        0 => {
            let c1 = [field(27, 2) << 2 | field(24, 2), field(20, 4), field(16, 4)].map(ext4);
            let c2 = [12, 8, 4].map(|s| ext4(field(s, 4)));
            let d = DISTANCES[(field(2, 2) << 1 | field(0, 1)) as usize];
            Head::Colors([[c1, c2.map(|v| v + d), c2, c2.map(|v| v - d)]; 2], false)
        }
        // H: two colors on each side.
        1 => {
            let q1 = [
                field(27, 4),
                field(24, 3) << 1 | field(20, 1),
                field(19, 1) << 3 | field(15, 3),
            ];
            let q2 = [11, 7, 3].map(|s| field(s, 4));
            // The order of the two colors is the distance's last bit.
            let d = DISTANCES[(field(2, 1) << 2 | field(0, 1) << 1 | i32::from(q1 >= q2)) as usize];
            let (c1, c2) = (q1.map(ext4), q2.map(ext4));
            Head::Colors(
                [[
                    c1.map(|v| v + d),
                    c1.map(|v| v - d),
                    c2.map(|v| v + d),
                    c2.map(|v| v - d),
                ]; 2],
                false,
            )
        }
        _ => {
            let low = |shift: u32, bits: u32| (lo >> shift & ((1 << bits) - 1)) as i32;
            Head::Plane(
                [
                    ext6(field(25, 6)),
                    ext7(field(24, 1) << 6 | field(17, 6)),
                    ext6(field(16, 1) << 5 | field(11, 2) << 3 | field(7, 3)),
                ],
                [ext6(field(2, 5) << 1 | field(0, 1)), ext7(low(25, 7)), ext6(low(19, 6))],
                [ext6(low(13, 6)), ext7(low(6, 7)), ext6(low(0, 6))],
            )
        }
    }
}

/// Decodes a block, giving `put` each pixel's place in rows and its color, `None` for a hole.
#[inline(always)]
fn color(b: [u8; 8], holes: bool, mut put: impl FnMut(usize, Option<[u8; 3]>)) {
    let v = u64::from_be_bytes(b);
    let (hi, lo) = ((v >> 32) as u32, v as u32);
    // With holes, the bit that would say whether the block is differential says whether it's without any.
    let bit = hi & 2 != 0;
    let punch = holes && !bit;
    match head(hi, lo, bit || holes, punch) {
        Head::Colors(colors, over) => {
            let colors = colors.map(|h| h.map(clamped));
            for p in 0..16 {
                let i = (lo >> (16 + p) & 1) << 1 | (lo >> p & 1);
                let second = if over { p & 2 != 0 } else { p >= 8 };
                let c = (!punch || i != 2).then_some(colors[usize::from(second)][i as usize]);
                put(in_rows(p), c);
            }
        }
        Head::Plane(o, h, v) => {
            for i in 0..16 {
                let (x, y) = ((i & 3) as i32, (i >> 2) as i32);
                let c = std::array::from_fn(|k| (x * (h[k] - o[k]) + y * (v[k] - o[k]) + 4 * o[k] + 2) >> 2);
                put(i, Some(clamped(c)));
            }
        }
    }
}

#[inline]
pub(super) fn rgb(b: &[u8; 8], out: &mut [[u8; 3]; 16]) {
    color(*b, false, |i, c| out[i] = c.unwrap_or_default());
}

#[inline]
pub(super) fn rgb_a1(b: &[u8; 8], out: &mut [[u8; 4]; 16]) {
    color(*b, true, |i, c| out[i] = c.map_or([0; 4], |[r, g, b]| [r, g, b, 255]));
}

#[inline]
pub(super) fn rgba(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let [alpha, rgb] = halves(b);
    color(rgb, false, |i, c| {
        let [r, g, b] = c.unwrap_or_default();
        out[i] = [r, g, b, 0];
    });
    eac(alpha, |i, step, mult| {
        out[i][3] = (i32::from(alpha[0]) + step * mult).clamp(0, 255) as u8;
    });
}

fn halves(b: &[u8; 16]) -> [[u8; 8]; 2] {
    let halves = b.as_chunks::<8>().0;
    [halves[0], halves[1]]
}

/// Gives `put` each pixel's place in rows, its step and the block's multiplier.
#[inline(always)]
fn eac(b: [u8; 8], mut put: impl FnMut(usize, i32, i32)) {
    let bits = u64::from_be_bytes(b);
    let table = &TABLES[usize::from(b[1] & 15)];
    for p in 0..16 {
        put(
            in_rows(p),
            table[(bits >> (45 - 3 * p) & 7) as usize],
            i32::from(b[1] >> 4),
        );
    }
}

/// A multiplier for 11 bits: 0 means an eighth of 1.
fn eighths(mult: i32) -> i32 {
    if mult == 0 { 1 } else { mult * 8 }
}

/// The 16 values of an unsigned 11-bit block, widened to 16 bits.
#[inline]
fn wide(b: [u8; 8]) -> [u16; 16] {
    let mut out = [0; 16];
    let base = i32::from(b[0]) * 8 + 4;
    eac(b, |i, step, mult| {
        let v = (base + step * eighths(mult)).clamp(0, 2047) as u16;
        out[i] = v << 5 | v >> 6;
    });
    out
}

/// The 16 values of a signed 11-bit block, widened to 16 bits.
#[inline]
fn wide_signed(b: [u8; 8]) -> [i16; 16] {
    let mut out = [0; 16];
    let base = i32::from(b[0].cast_signed()).max(-127) * 8;
    eac(b, |i, step, mult| {
        let v = (base + step * eighths(mult)).clamp(-1023, 1023);
        let size = v.unsigned_abs() as i16;
        let size = size << 5 | size >> 5;
        out[i] = if v < 0 { -size } else { size };
    });
    out
}

#[inline]
pub(super) fn r11(b: &[u8; 8], out: &mut [[u8; 2]; 16]) {
    *out = wide(*b).map(u16::to_ne_bytes);
}

#[inline]
pub(super) fn r11s(b: &[u8; 8], out: &mut [[u8; 2]; 16]) {
    *out = wide_signed(*b).map(i16::to_ne_bytes);
}

fn pair(r: [u8; 2], g: [u8; 2]) -> [u8; 4] {
    [r[0], r[1], g[0], g[1]]
}

#[inline]
pub(super) fn rg11(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let [r, g] = halves(b).map(wide);
    *out = std::array::from_fn(|i| pair(r[i].to_ne_bytes(), g[i].to_ne_bytes()));
}

#[inline]
pub(super) fn rg11s(b: &[u8; 16], out: &mut [[u8; 4]; 16]) {
    let [r, g] = halves(b).map(wide_signed);
    *out = std::array::from_fn(|i| pair(r[i].to_ne_bytes(), g[i].to_ne_bytes()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eleven_bits_reach_both_ends() {
        // The largest base and multiplier, first a step up for every pixel, then down.
        assert_eq!(wide([255, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]), [65535; 16]);
        assert_eq!(wide([0, 0xF0, 0, 0, 0, 0, 0, 0]), [0; 16]);
        assert_eq!(
            wide_signed([127, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
            [32767; 16]
        );
        assert_eq!(wide_signed([0x80, 0xF0, 0, 0, 0, 0, 0, 0]), [-32767; 16]);
    }
}
