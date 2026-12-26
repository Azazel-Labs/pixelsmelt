//! ASTC, two-dimensional, low dynamic range.
//!
//! A block that's invalid, or uses the HDR modes this doesn't have, is magenta, as the specification asks of a decoder
//! for the LDR profile.
//!
//! The specification has sRGB images interpolated a little differently from linear ones. Over 8-bit endpoints the two
//! give the same bytes, so there's one path here.

type Rgba = [u8; 4];

/// The color of a block that can't be decoded.
const ERROR: Rgba = [255, 0, 255, 255];

/// For each range of integers: 1 for a trit in each value, 2 for a quint, 0 for neither, and the bits beside it.
const LAYOUT: [(u8, u8); 21] = [
    (0, 1),
    (1, 0),
    (0, 2),
    (2, 0),
    (1, 1),
    (0, 3),
    (2, 1),
    (1, 2),
    (0, 4),
    (2, 2),
    (1, 3),
    (0, 5),
    (2, 3),
    (1, 4),
    (0, 6),
    (2, 4),
    (1, 5),
    (0, 7),
    (2, 5),
    (1, 6),
    (0, 8),
];

/// Weights use only the first of the ranges, and colors none of the first.
const WEIGHT_RANGES: usize = 12;
const FIRST_COLOR_RANGE: usize = 4;

/// How many values are in a range.
const fn count_of(range: usize) -> usize {
    let (kind, bits) = LAYOUT[range];
    [1, 3, 5][kind as usize] << bits
}

/// The bits `n` values of a range take.
const fn bits_of(n: usize, range: usize) -> usize {
    let (kind, bits) = LAYOUT[range];
    let plain = n * bits as usize;
    match kind {
        1 => plain + (8 * n).div_ceil(5),
        2 => plain + (7 * n).div_ceil(3),
        _ => plain,
    }
}

const fn bit(x: u32, i: u32) -> u32 {
    (x >> i) & 1
}

/// The five trits packed in 8 bits.
const fn trits(t: u32) -> [u8; 5] {
    let (c, t4, t3);
    if (t >> 2) & 7 == 7 {
        c = ((t >> 5) & 7) << 2 | (t & 3);
        t4 = 2;
        t3 = 2;
    } else {
        c = t & 31;
        if (t >> 5) & 3 == 3 {
            t4 = 2;
            t3 = bit(t, 7);
        } else {
            t4 = bit(t, 7);
            t3 = (t >> 5) & 3;
        }
    }
    let (t2, t1, t0);
    if c & 3 == 3 {
        t2 = 2;
        t1 = bit(c, 4);
        t0 = bit(c, 3) << 1 | (bit(c, 2) & !bit(c, 3) & 1);
    } else if (c >> 2) & 3 == 3 {
        t2 = 2;
        t1 = 2;
        t0 = c & 3;
    } else {
        t2 = bit(c, 4);
        t1 = (c >> 2) & 3;
        t0 = bit(c, 1) << 1 | (bit(c, 0) & !bit(c, 1) & 1);
    }
    [t0 as u8, t1 as u8, t2 as u8, t3 as u8, t4 as u8]
}

/// The three quints packed in 7 bits.
const fn quints(q: u32) -> [u8; 3] {
    let (q0, q1, q2);
    if (q >> 1) & 3 == 3 && (q >> 5) & 3 == 0 {
        q2 = bit(q, 0) << 2 | (bit(q, 4) & !bit(q, 0) & 1) << 1 | (bit(q, 3) & !bit(q, 0) & 1);
        q1 = 4;
        q0 = 4;
    } else {
        let c;
        if (q >> 1) & 3 == 3 {
            q2 = 4;
            c = ((q >> 3) & 3) << 3 | (!(q >> 5) & 3) << 1 | bit(q, 0);
        } else {
            q2 = (q >> 5) & 3;
            c = q & 31;
        }
        if c & 7 == 5 {
            q1 = 4;
            q0 = (c >> 3) & 3;
        } else {
            q1 = (c >> 3) & 3;
            q0 = c & 7;
        }
    }
    [q0 as u8, q1 as u8, q2 as u8]
}

static TRITS: [[u8; 5]; 256] = {
    let mut out = [[0; 5]; 256];
    let mut i = 0;
    while i < 256 {
        out[i] = trits(i as u32);
        i += 1;
    }
    out
};

static QUINTS: [[u8; 3]; 128] = {
    let mut out = [[0; 3]; 128];
    let mut i = 0;
    while i < 128 {
        out[i] = quints(i as u32);
        i += 1;
    }
    out
};

/// Reads values of a range from bit `at` of `v` on.
fn integers(v: u128, at: usize, range: usize, out: &mut [u8]) {
    let (kind, bits) = LAYOUT[range];
    let b = u32::from(bits);
    let mask = (1u64 << b) - 1;
    let end = at + bits_of(out.len(), range);
    // A last group cut short reads as if zeros followed.
    let v = if end >= 128 { v } else { v & ((1 << end) - 1) };
    let mut v = v.checked_shr(at as u32).unwrap_or(0);
    match kind {
        0 => {
            for o in out {
                *o = (v as u64 & mask) as u8;
                v >>= b;
            }
        }
        1 => {
            for group in out.chunks_mut(5) {
                let x = v as u64;
                v >>= 5 * b + 8;
                let t = (x >> b & 3)
                    | (x >> (2 * b + 2) & 3) << 2
                    | (x >> (3 * b + 4) & 1) << 4
                    | (x >> (4 * b + 5) & 3) << 5
                    | (x >> (5 * b + 7) & 1) << 7;
                let high = TRITS[t as usize];
                let low = [0, b + 2, 2 * b + 4, 3 * b + 5, 4 * b + 7];
                for ((o, h), l) in group.iter_mut().zip(high).zip(low) {
                    *o = h << b | (x >> l & mask) as u8;
                }
            }
        }
        _ => {
            for group in out.chunks_mut(3) {
                let x = v as u64;
                v >>= 3 * b + 7;
                let t = (x >> b & 7) | (x >> (2 * b + 3) & 3) << 3 | (x >> (3 * b + 5) & 3) << 5;
                let high = QUINTS[t as usize];
                let low = [0, b + 3, 2 * b + 5];
                for ((o, h), l) in group.iter_mut().zip(high).zip(low) {
                    *o = h << b | (x >> l & mask) as u8;
                }
            }
        }
    }
}

/// `v`'s `bits` repeated until they fill `to`.
const fn repeated(v: u32, bits: u32, to: u32) -> u32 {
    let (mut r, mut have) = (0, 0);
    while have < to {
        r = r << bits | v;
        have += bits;
    }
    r >> (have - to)
}

/// The color, 0 to 255, that value `v` of a range means.
const fn color_of(range: usize, v: u32) -> u8 {
    let (kind, bits) = LAYOUT[range];
    let bits = bits as u32;
    if kind == 0 {
        return repeated(v, bits, 8) as u8;
    }
    let m = v & ((1 << bits) - 1);
    let a = if m & 1 != 0 { 0x1ff } else { 0 };
    let h = m >> 1;
    let (b, c) = match (kind, bits) {
        (1, 1) => (0, 204),
        (1, 2) => (h << 8 | h << 4 | h << 2 | h << 1, 93),
        (1, 3) => (h << 7 | h << 2 | h, 44),
        (1, 4) => (h << 6 | h, 22),
        (1, 5) => (h << 5 | h >> 2, 11),
        (1, _) => (h << 4 | h >> 4, 5),
        (_, 1) => (0, 113),
        (_, 2) => (h << 8 | h << 3 | h << 2, 54),
        (_, 3) => (h << 7 | h << 1 | h >> 1, 26),
        (_, 4) => (h << 6 | h >> 1, 13),
        _ => (h << 5 | h >> 3, 6),
    };
    let t = ((v >> bits) * c + b) ^ a;
    ((a & 0x80) | (t >> 2)) as u8
}

/// The weight, 0 to 64, that value `v` of a range means.
const fn weight_of(range: usize, v: u32) -> u8 {
    let (kind, bits) = LAYOUT[range];
    let bits = bits as u32;
    let t = if kind == 0 {
        repeated(v, bits, 6)
    } else if bits == 0 {
        if kind == 1 {
            [0, 32, 63, 0, 0][v as usize]
        } else {
            [0, 16, 32, 47, 63][v as usize]
        }
    } else {
        let m = v & ((1 << bits) - 1);
        let a = if m & 1 != 0 { 0x7f } else { 0 };
        let h = m >> 1;
        let (b, c) = match (kind, bits) {
            (1, 1) => (0, 50),
            (1, 2) => (h << 6 | h << 2 | h, 23),
            (1, _) => (h << 5 | h, 11),
            (_, 1) => (0, 28),
            _ => (h << 6 | h << 1, 13),
        };
        let t = ((v >> bits) * c + b) ^ a;
        (a & 0x20) | (t >> 2)
    };
    (if t > 32 { t + 1 } else { t }) as u8
}

static COLORS: [[u8; 256]; 21] = {
    let mut out = [[0; 256]; 21];
    let mut r = FIRST_COLOR_RANGE;
    while r < 21 {
        let mut v = 0;
        while v < count_of(r) {
            out[r][v] = color_of(r, v as u32);
            v += 1;
        }
        r += 1;
    }
    out
};

static WEIGHTS: [[u8; 32]; WEIGHT_RANGES] = {
    let mut out = [[0; 32]; WEIGHT_RANGES];
    let mut r = 0;
    while r < WEIGHT_RANGES {
        let mut v = 0;
        while v < count_of(r) {
            out[r][v] = weight_of(r, v as u32);
            v += 1;
        }
        r += 1;
    }
    out
};

/// A block's grid of weights: its size, their range, and whether there are two of them.
#[derive(Clone, Copy)]
struct Grid {
    w: u32,
    h: u32,
    range: usize,
    dual: bool,
}

impl Grid {
    fn weights(self) -> usize {
        (self.w * self.h) as usize * (1 + usize::from(self.dual))
    }

    fn bits(self) -> usize {
        bits_of(self.weights(), self.range)
    }

    /// Reads the 11 bits that say it, or `None` for those that say nothing.
    fn read(m: u32) -> Option<Self> {
        let mut base = bit(m, 4);
        let mut high = bit(m, 9);
        let mut dual = bit(m, 10) != 0;
        let a = (m >> 5) & 3;
        let (w, h);
        if m & 3 != 0 {
            base |= (m & 3) << 1;
            let b = (m >> 7) & 3;
            (w, h) = match (m >> 2) & 3 {
                0 => (b + 4, a + 2),
                1 => (b + 8, a + 2),
                2 => (a + 2, b + 8),
                _ if m & 0x100 != 0 => ((b & 1) + 2, a + 2),
                _ => (a + 2, (b & 1) + 6),
            };
        } else {
            if (m >> 2) & 3 == 0 {
                return None;
            }
            base |= ((m >> 2) & 3) << 1;
            (w, h) = match ((m >> 7) & 3, a) {
                (0, _) => (12, a + 2),
                (1, _) => (a + 2, 12),
                (2, _) => {
                    (dual, high) = (false, 0);
                    (a + 6, ((m >> 9) & 3) + 6)
                }
                (_, 0) => (6, 10),
                (_, 1) => (10, 6),
                _ => return None,
            };
        }
        let grid = Self {
            w,
            h,
            range: (base - 2 + 6 * high) as usize,
            dual,
        };
        (grid.weights() <= 64 && (24..=96).contains(&grid.bits())).then_some(grid)
    }
}

/// Which pixels belong to which part of a block: a function of the pattern's number and the pixel's place.
struct Pattern {
    seeds: [u32; 8],
    offset: u32,
    parts: u32,
    small: bool,
}

impl Pattern {
    fn new(number: u32, parts: u32, pixels: u32) -> Self {
        let number = number + (parts - 1) * 1024;
        let mut p = number;
        p ^= p >> 15;
        p = p.wrapping_sub(p << 17);
        p = p.wrapping_add(p << 7);
        p = p.wrapping_add(p << 4);
        p ^= p >> 5;
        p = p.wrapping_add(p << 16);
        p ^= p >> 7;
        p ^= p >> 3;
        p ^= p << 6;
        p ^= p >> 17;
        let three = if parts == 3 { 6 } else { 5 };
        let other = if number & 2 != 0 { 4 } else { 5 };
        let shifts = if number & 1 != 0 {
            [other, three]
        } else {
            [three, other]
        };
        Self {
            seeds: std::array::from_fn(|i| {
                let s = (p >> (4 * i)) & 15;
                (s * s) >> shifts[i % 2]
            }),
            offset: p,
            parts,
            small: pixels < 31,
        }
    }

    fn part(&self, x: u32, y: u32) -> usize {
        let (x, y) = if self.small { (x << 1, y << 1) } else { (x, y) };
        let value = |i: usize| {
            if i as u32 >= self.parts {
                return 0;
            }
            (self.seeds[2 * i] * x + self.seeds[2 * i + 1] * y + (self.offset >> (14 - 4 * i))) & 0x3f
        };
        // The first of the largest.
        let (mut best, mut most) = (0, value(0));
        for i in 1..4 {
            let v = value(i);
            if v > most {
                (best, most) = (i, v);
            }
        }
        best
    }
}

/// A base and an offset packed in two bytes: the offset, signed, and the base.
fn offset_and_base(a: i32, b: i32) -> (i32, i32) {
    let base = (b >> 1) | (a & 0x80);
    let offset = (a >> 1) & 0x3f;
    (if offset & 0x20 != 0 { offset - 0x40 } else { offset }, base)
}

/// Undoes what's done to colors near gray to spend fewer bits on them.
fn uncontracted(c: [i32; 4]) -> [i32; 4] {
    [(c[0] + c[2]) >> 1, (c[1] + c[2]) >> 1, c[2], c[3]]
}

/// The two colors that a part's values mean in one of the ways there are of writing them, or `None` for an HDR one.
fn endpoints(way: u8, v: &[i32; 8]) -> Option<[[i32; 4]; 2]> {
    let clamp = |c: [i32; 4]| c.map(|x| x.clamp(0, 255));
    let scaled = |a0, a1| {
        let c = [v[0], v[1], v[2]].map(|c| (c * v[3]) >> 8);
        [[c[0], c[1], c[2], a0], [v[0], v[1], v[2], a1]]
    };
    Some(match way {
        0 => [[v[0], v[0], v[0], 255], [v[1], v[1], v[1], 255]],
        1 => {
            let l0 = (v[0] >> 2) | (v[1] & 0xc0);
            let l1 = (l0 + (v[1] & 0x3f)).min(255);
            [[l0, l0, l0, 255], [l1, l1, l1, 255]]
        }
        4 => [[v[0], v[0], v[0], v[2]], [v[1], v[1], v[1], v[3]]],
        5 => {
            let ((d0, b0), (d1, b1)) = (offset_and_base(v[1], v[0]), offset_and_base(v[3], v[2]));
            let l = b0 + d0;
            [clamp([b0, b0, b0, b1]), clamp([l, l, l, b1 + d1])]
        }
        6 => scaled(255, 255),
        10 => scaled(v[4], v[5]),
        8 | 12 => {
            let a = if way == 12 { [v[6], v[7]] } else { [255; 2] };
            let (e0, e1) = ([v[0], v[2], v[4], a[0]], [v[1], v[3], v[5], a[1]]);
            if v[1] + v[3] + v[5] >= v[0] + v[2] + v[4] {
                [e0, e1]
            } else {
                [uncontracted(e1), uncontracted(e0)]
            }
        }
        9 | 13 => {
            let mut e0 = [0, 0, 0, 255];
            let mut e1 = e0;
            for c in 0..if way == 13 { 4 } else { 3 } {
                let (d, b) = offset_and_base(v[2 * c + 1], v[2 * c]);
                (e0[c], e1[c]) = (b, b + d);
            }
            if e1[0] + e1[1] + e1[2] >= e0[0] + e0[1] + e0[2] {
                [clamp(e0), clamp(e1)]
            } else {
                [clamp(uncontracted(e1)), clamp(uncontracted(e0))]
            }
        }
        _ => return None,
    })
}

/// Where each pixel along one axis of a block falls between the points of its grid: the point before it, and how far
/// past that in sixteenths.
fn steps(pixels: u32, points: u32) -> [(usize, u32); 12] {
    let d = (1024 + pixels / 2) / (pixels - 1);
    std::array::from_fn(|i| {
        let at = (d * i as u32 * (points - 1) + 32) >> 6;
        ((at >> 4) as usize, at & 15)
    })
}

/// Every pixel's weight in one plane, from those of the grid (which are zero past its end).
fn spread(grid: Grid, weights: &[u8; 96], plane: usize, bw: u32, bh: u32) -> [u8; 144] {
    let mut out = [0; 144];
    let planes = 1 + usize::from(grid.dual);
    let across = grid.w as usize * planes;
    let (xs, ys) = (steps(bw, grid.w), steps(bh, grid.h));
    for (row, (gy, fy)) in out.chunks_exact_mut(bw as usize).zip(ys).take(bh as usize) {
        for (o, (gx, fx)) in row.iter_mut().zip(xs) {
            // A point past the grid is only ever given no weight.
            let at = gy * across + gx * planes + plane;
            let w = |i: usize| u32::from(weights[at + i]);
            let w11 = (fx * fy + 8) >> 4;
            let sum = w(0) * (16 + w11 - fx - fy)
                + w(planes) * (fx - w11)
                + w(across) * (fy - w11)
                + w(across + planes) * w11;
            *o = ((sum + 8) >> 4) as u8;
        }
    }
    out
}

/// Decodes one block of `bw` by `bh` pixels into the first `bw * bh` of `out`.
pub(super) fn decode(b: &[u8; 16], bw: u32, bh: u32, out: &mut [Rgba; 144]) {
    let out = &mut out[..(bw * bh) as usize];
    let v = u128::from_le_bytes(*b);
    if v & 0x1ff == 0x1fc {
        // One color all over, in 16 bits a channel.
        let ok = (v >> 9) & 7 == 6;
        let color = std::array::from_fn(|i| {
            let c = (v >> (64 + 16 * i)) as u16;
            ((u32::from(c) * 255 + 32767) / 65535) as u8
        });
        out.fill(if ok { color } else { ERROR });
    } else if parts(v, bw, bh, out).is_none() {
        out.fill(ERROR);
    }
}

/// Decodes a block of any other kind, or gives `None` if it isn't valid.
fn parts(v: u128, bw: u32, bh: u32, out: &mut [Rgba]) -> Option<()> {
    let grid = Grid::read(v as u32 & 0x7ff).filter(|g| g.w <= bw && g.h <= bh)?;
    let count = (v >> 11) as usize & 3;
    let parts = count + 1;
    if parts == 4 && grid.dual {
        return None;
    }
    // Weights are at the top, bits in reverse; how colors are written may go on below them.
    let mut below = 128 - grid.bits();
    let mut ways = [0u8; 4];
    let (number, start) = if parts == 1 {
        ways[0] = (v >> 13) as u8 & 15;
        (0, 17)
    } else {
        let kind = (v >> 23) as u32 & 63;
        if kind & 3 == 0 {
            ways = [(kind >> 2) as u8; 4];
        } else {
            let more = 3 * parts - 4;
            below = below.checked_sub(more)?;
            let kind = kind | ((v >> below) as u32 & ((1 << more) - 1)) << 6;
            let base = (kind & 3) - 1;
            for (i, way) in ways[..parts].iter_mut().enumerate() {
                let class = bit(kind, 2 + i as u32) + base;
                *way = (class << 2 | (kind >> (2 + parts + 2 * i)) & 3) as u8;
            }
        }
        ((v >> 13) as u32 & 0x3ff, 29)
    };
    let ways = &ways[..parts];
    if grid.dual {
        below = below.checked_sub(2)?;
    }
    let second = (v >> below) as usize & 3;
    let values = |way: u8| 2 * (usize::from(way >> 2) + 1);
    let total: usize = ways.iter().map(|&w| values(w)).sum();
    let room = below.checked_sub(start)?;
    if total > 18 {
        return None;
    }
    // Colors take the finest range that fits.
    let range = (FIRST_COLOR_RANGE..21).rev().find(|&r| bits_of(total, r) <= room)?;
    let mut colors = [0u8; 18];
    integers(v, start, range, &mut colors[..total]);

    // Each part's first color, and the way to its second: a pixel is (first * 64 + 32 + way * weight) / 64.
    let mut ends = [([0i32; 4], [0i32; 4]); 4];
    let mut left = &colors[..];
    for (end, &way) in ends.iter_mut().zip(ways) {
        let (mine, rest) = left.split_at(values(way));
        left = rest;
        let mut vals = [0i32; 8];
        for (v, &c) in vals.iter_mut().zip(mine) {
            *v = i32::from(COLORS[range][usize::from(c)]);
        }
        let [a, b] = endpoints(way, &vals)?;
        *end = (a.map(|a| a * 64 + 32), std::array::from_fn(|c| b[c] - a[c]));
    }

    let mut weights = [0u8; 96];
    let n = grid.weights();
    integers(v.reverse_bits(), 0, grid.range, &mut weights[..n]);
    for w in &mut weights[..n] {
        *w = WEIGHTS[grid.range][usize::from(*w)];
    }
    let first = spread(grid, &weights, 0, bw, bh);
    let mix = |(a, d): &([i32; 4], [i32; 4]), w: [i32; 4]| std::array::from_fn(|c| ((a[c] + d[c] * w[c]) >> 6) as u8);
    if parts == 1 && !grid.dual {
        for (o, w) in out.iter_mut().zip(first) {
            *o = mix(&ends[0], [i32::from(w); 4]);
        }
        return Some(());
    }
    let other = if grid.dual {
        spread(grid, &weights, 1, bw, bh)
    } else {
        [0; 144]
    };
    let pattern = (parts > 1).then(|| Pattern::new(number, parts as u32, bw * bh));
    for (i, o) in out.iter_mut().enumerate() {
        let part = pattern.as_ref().map_or(0, |p| p.part(i as u32 % bw, i as u32 / bw));
        let mut w = [i32::from(first[i]); 4];
        if grid.dual {
            w[second] = i32::from(other[i]);
        }
        *o = mix(&ends[part], w);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_color_all_over() {
        let mut v: u128 = 0x1fc | (3 << 10) | (((1u128 << 52) - 1) << 12);
        v |= 0xffff << 64 | 0x8080 << 80 | 0xffff << 112;
        let mut out = [[0u8; 4]; 144];
        decode(&v.to_le_bytes(), 4, 4, &mut out);
        assert_eq!(out[..16], [[255, 128, 0, 255]; 16]);
    }

    /// A block astcenc 5.7.1 made, and what it decodes it to, which cuts where this rounds.
    #[test]
    fn as_the_reference_decodes_it() {
        let raw = [
            0x51, 0xe8, 0x84, 0x29, 0xd3, 0x97, 0xfa, 0xb5, 0x0b, 0xdc, 0xfe, 0x74, 0x90, 0xc1, 0x74, 0x7f,
        ];
        let want = [
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [99, 99, 98],
            [97, 96, 94],
            [95, 94, 90],
            [95, 94, 90],
            [95, 94, 90],
            [80, 74, 68],
            [60, 55, 47],
            [70, 64, 57],
            [70, 64, 57u8],
        ];
        let mut out = [[0u8; 4]; 144];
        decode(&raw, 4, 4, &mut out);
        for (o, w) in out.iter().zip(&want) {
            assert!((0..3).all(|c| o[c].abs_diff(w[c]) <= 1) && o[3] == 255, "{out:?}");
        }
    }

    #[test]
    fn nonsense_is_magenta() {
        let mut out = [[0u8; 4]; 144];
        decode(&[0; 16], 4, 4, &mut out);
        assert_eq!(out[0], ERROR);
    }
}
