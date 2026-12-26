//! PVRTC, the blocks of Imagination's GPUs and so of older iPhones.
//!
//! Unlike every other kind, a block isn't a picture of its own. It has two colors, and each pixel mixes two images made
//! by stretching all the blocks' first colors, and all their second ones, over the whole picture. So a pixel needs the
//! four blocks around it, which wrap around the edges, and in the 2-bit kind some pixels take how to mix from the ones
//! beside them.

/// One of a block's two colors: red, green and blue of 5 bits, and alpha of 4.
type Color = [u16; 4];

/// How a block says how its pixels are mixed.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mix {
    /// Every pixel by itself.
    #[default]
    Each,
    /// 4 bits: every pixel by itself, one way of them clear.
    Holes,
    /// 2 bits: every other pixel, the rest being the mean of the four around them.
    Around,
    /// The mean of the ones left and right.
    Across,
    /// The mean of the ones above and below.
    Down,
}

/// Added to a mix, which is at most 8, for a pixel that's clear.
const CLEAR: u8 = 16;

/// The pixels of `w` by `h`. Blocks are `bw` by 4, 8 for the 2-bit kind and 4 for the 4-bit one, and there are at least
/// two each way however small the picture is.
pub(super) fn decompress((w, h): (usize, usize), bw: usize, blocks: &[u8], out: &mut [u8]) {
    let (across, down) = (w.div_ceil(bw).max(2), h.div_ceil(4).max(2));
    let blocks = blocks.as_chunks::<8>().0;
    let wide = across * bw;
    let mut colors = vec![[Color::default(); 2]; across * down];
    let mut kinds = vec![Mix::Each; across * down];
    let mut mixes = vec![0u8; wide * down * 4];
    for y in 0..down {
        for x in 0..across {
            let Some(b) = blocks.get(place(x, y, across.min(down))) else {
                continue;
            };
            let [a, b, c, d, rest @ ..] = *b;
            let ends = u32::from_le_bytes(rest);
            let i = y * across + x;
            colors[i] = [first(ends), second(ends)];
            let to = &mut mixes[y * 4 * wide + x * bw..];
            kinds[i] = read_mixes(u32::from_le_bytes([a, b, c, d]), ends & 1 != 0, (wide, bw), to);
        }
    }

    // The corners of the four colors a pixel is between are the middles of blocks.
    let steps = bw as u16 * 4;
    let px = out.as_chunks_mut::<4>().0;
    for (y, row) in px.chunks_exact_mut(w).enumerate() {
        let (top, dy) = ((y + down * 4 - 2) / 4 % down, ((y + 2) % 4) as u16);
        let below = (top + 1) % down;
        for (x, o) in row.iter_mut().enumerate() {
            let (left, dx) = ((x + wide - bw / 2) / bw % across, ((x + bw / 2) % bw) as u16);
            let right = (left + 1) % across;
            let corners = [
                (&colors[top * across + left], (bw as u16 - dx) * (4 - dy)),
                (&colors[top * across + right], dx * (4 - dy)),
                (&colors[below * across + left], (bw as u16 - dx) * dy),
                (&colors[below * across + right], dx * dy),
            ];
            let kind = kinds[y / 4 * across + x / bw];
            let mix = mix_of(&mixes, kind, (x, y), (wide, down * 4));
            let by = i32::from(mix % CLEAR);
            *o = std::array::from_fn(|c| {
                let of = |which: usize| {
                    let sum = corners.iter().map(|(ends, n)| ends[which][c] * n).sum();
                    i32::from(widen(sum, steps, c == 3))
                };
                ((of(0) * (8 - by) + of(1) * by) / 8) as u8
            });
            if mix >= CLEAR {
                o[3] = 0;
            }
        }
    }
}

/// Where the block at `x`, `y` is: their bits in turn, y's first, as far as the shorter side goes, then what's left of
/// the longer one.
fn place(x: usize, y: usize, least: usize) -> usize {
    let bits = least.next_power_of_two().trailing_zeros();
    let low = (0..bits).fold(0, |n, i| n | (y >> i & 1) << (2 * i) | (x >> i & 1) << (2 * i + 1));
    low | (x.max(y) >> bits) << (2 * bits)
}

fn five(v: u32, bits: u32) -> u16 {
    let v = v & ((1 << bits) - 1);
    (v << (5 - bits) | v >> (2 * bits - 5)) as u16
}

fn first(v: u32) -> Color {
    if v >> 15 & 1 == 1 {
        [five(v >> 10, 5), five(v >> 5, 5), five(v >> 1, 4), 15]
    } else {
        [
            five(v >> 8, 4),
            five(v >> 4, 4),
            five(v >> 1, 3),
            (v >> 12 & 7) as u16 * 2,
        ]
    }
}

fn second(v: u32) -> Color {
    if v >> 31 == 1 {
        [five(v >> 26, 5), five(v >> 21, 5), five(v >> 16, 5), 15]
    } else {
        [
            five(v >> 24, 4),
            five(v >> 20, 4),
            five(v >> 16, 4),
            (v >> 28 & 7) as u16 * 2,
        ]
    }
}

/// The sum of four colors by how near they are, in all `steps`, as 8 bits.
fn widen(sum: u16, steps: u16, alpha: bool) -> u16 {
    let shift = steps.trailing_zeros();
    if alpha {
        (sum >> shift) + (sum >> (shift - 4))
    } else {
        (sum >> (shift + 2)) + (sum >> (shift - 3))
    }
}

/// How each pixel of a block is mixed, from 0 for all of the first color to 8 for all of the second.
fn read_mixes(mut bits: u32, other: bool, (wide, bw): (usize, usize), out: &mut [u8]) -> Mix {
    const STEPS: [u8; 4] = [0, 3, 5, 8];
    let two = |bits: u32, i: usize| (bits >> (2 * i) & 3) as usize;
    if bw == 4 {
        let steps = if other { [0, 4, 4 + CLEAR, 8] } else { STEPS };
        for i in 0..16 {
            out[i / 4 * wide + i % 4] = steps[two(bits, i)];
        }
        return if other { Mix::Holes } else { Mix::Each };
    }
    if !other {
        for i in 0..32 {
            out[i / 8 * wide + i % 8] = (bits >> i & 1) as u8 * 8;
        }
        return Mix::Each;
    }
    // The lowest bit says whether it's all four around or two. If two, the lowest of the middle pixel says which. Those
    // two pixels then have a bit each, which stands for both of theirs.
    let mut kind = Mix::Around;
    if bits & 1 == 1 {
        kind = if bits >> 20 & 1 == 1 { Mix::Down } else { Mix::Across };
        bits = bits & !(1 << 20) | (bits >> 21 & 1) << 20;
    }
    bits = bits & !1 | bits >> 1 & 1;
    for i in 0..16 {
        let y = i / 4;
        out[y * wide + i % 4 * 2 + y % 2] = STEPS[two(bits, i)];
    }
    kind
}

fn mix_of(mixes: &[u8], kind: Mix, (x, y): (usize, usize), (w, h): (usize, usize)) -> u8 {
    let at = |x: usize, y: usize| u16::from(mixes[y % h * w + x % w]);
    if matches!(kind, Mix::Each | Mix::Holes) || (x ^ y) & 1 == 0 {
        return mixes[y * w + x];
    }
    let across = || at(x + w - 1, y) + at(x + 1, y);
    let down = || at(x, y + h - 1) + at(x, y + 1);
    (match kind {
        Mix::Across => across().div_ceil(2),
        Mix::Down => down().div_ceil(2),
        _ => (across() + down() + 2) / 4,
    }) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_in_z_order() {
        let order = |w: usize, h: usize| -> Vec<usize> {
            (0..h)
                .flat_map(|y| (0..w).map(move |x| place(x, y, w.min(h))))
                .collect()
        };
        assert_eq!(order(2, 2), [0, 2, 1, 3]);
        assert_eq!(order(4, 2), [0, 2, 4, 6, 1, 3, 5, 7]);
        assert_eq!(order(2, 4), [0, 2, 1, 3, 4, 6, 5, 7]);
        for (w, h) in [(8, 8), (16, 4), (2, 32)] {
            let mut all = order(w, h);
            all.sort_unstable();
            assert!(all.into_iter().eq(0..w * h));
        }
    }

    #[test]
    fn one_color_everywhere() {
        // Opaque red first, half-clear blue second.
        let ends: u32 = 0x8000 | 31 << 10 | 4 << 28 | 15 << 16;
        let mut out = vec![0; 8 * 8 * 4];
        let block = |mixes: u32| [mixes.to_le_bytes(), ends.to_le_bytes()].concat().repeat(4);
        decompress((8, 8), 4, &block(0), &mut out);
        assert!(out.as_chunks().0.iter().all(|p| *p == [255, 0, 0, 255]));
        decompress((8, 8), 4, &block(u32::MAX), &mut out);
        assert!(
            out.as_chunks().0.iter().all(|p| *p == [0, 0, 255, 136]),
            "{:?}",
            &out[..4]
        );
    }
}
