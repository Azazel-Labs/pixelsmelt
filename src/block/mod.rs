//! Decompressing the blocks GPUs read: BC1 to BC7, ETC1, ETC2, EAC, ASTC and PVRTC.
//!
//! Every decoder here is our own, most of them first written for mipple, and is checked against independent ones in
//! `tests/blocks.rs`. Each takes one block and gives its pixels in rows, as the bytes [`Block::plain`] says, but for
//! PVRTC's, whose blocks mean nothing one at a time.

mod astc;
mod bc;
mod bc6h;
mod bc7;
mod etc;
mod pvrtc;
mod tables;

pub(crate) use bc7::MODES;

use crate::error::{Result, ensure};
use crate::{Block, Format};

impl Block {
    /// Decompresses one picture's blocks into memory of the caller's, as pixels of [`plain`](Self::plain)'s format, in
    /// rows from the top with no padding. It's [`Image::decompress`](crate::Image::decompress) for a program that
    /// keeps the blocks itself, and allocates nothing but for PVRTC.
    ///
    /// ```
    /// use pixelsmelt::Block;
    ///
    /// // Four pixels across and two down, all of them red.
    /// let mut out = [0; 4 * 2 * 4];
    /// Block::Bc1.decompress(4, 2, &[0, 0xF8, 0, 0, 0, 0, 0, 0], &mut out)?;
    /// assert_eq!(out[..4], [255, 0, 0, 255]);
    /// # Ok::<(), pixelsmelt::Error>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`Invalid`](crate::ErrorKind::Invalid) unless `blocks` and `out` are exactly as long as that size takes.
    pub fn decompress(self, width: u32, height: u32, blocks: &[u8], out: &mut [u8]) -> Result<()> {
        let (channels, sample) = self.plain();
        for (what, format, have) in [
            ("blocks", Format::Block(self), blocks.len()),
            ("pixels", Format::Plain(channels, sample), out.len()),
        ] {
            let need = format.bytes(width, height, 1);
            ensure!(
                have as u64 == need && need > 0,
                Invalid,
                "{have} bytes of {what} for {width} by {height} of {self}, which take {need}"
            );
        }
        decompress(self, width, height, blocks, out);
        Ok(())
    }
}

/// The pixels of one slice of `width` by `height`, out of its blocks, as [`Block::plain`]'s format.
///
/// `blocks` and `out` are exactly as long as the format says; the caller checks.
pub(crate) fn decompress(block: Block, width: u32, height: u32, blocks: &[u8], out: &mut [u8]) {
    let size = (width as usize, height as usize);
    match block {
        Block::Bc1 => each::<8, 4, 16>(size, (4, 4), blocks, out, bc::bc1),
        Block::Bc2 => each::<16, 4, 16>(size, (4, 4), blocks, out, bc::bc2),
        Block::Bc3 => each::<16, 4, 16>(size, (4, 4), blocks, out, bc::bc3),
        Block::Bc4 => each::<8, 1, 16>(size, (4, 4), blocks, out, bc::bc4),
        Block::Bc4S => shared::<8, 1, 16>(size, (4, 4), blocks, out, bc::bc4s),
        Block::Bc5 => each::<16, 2, 16>(size, (4, 4), blocks, out, bc::bc5),
        Block::Bc5S => shared::<16, 2, 16>(size, (4, 4), blocks, out, bc::bc5s),
        Block::Bc6h => shared::<16, 6, 16>(size, (4, 4), blocks, out, |b, o| bc6h::decode(b, false, o)),
        Block::Bc6hS => shared::<16, 6, 16>(size, (4, 4), blocks, out, |b, o| bc6h::decode(b, true, o)),
        Block::Bc7 => each::<16, 4, 16>(size, (4, 4), blocks, out, bc7::decode),
        Block::Etc1 | Block::Etc2 => shared::<8, 3, 16>(size, (4, 4), blocks, out, etc::rgb),
        Block::Etc2A1 => shared::<8, 4, 16>(size, (4, 4), blocks, out, etc::rgb_a1),
        Block::Etc2A8 => shared::<16, 4, 16>(size, (4, 4), blocks, out, etc::rgba),
        Block::EacR11 => shared::<8, 2, 16>(size, (4, 4), blocks, out, etc::r11),
        Block::EacR11S => shared::<8, 2, 16>(size, (4, 4), blocks, out, etc::r11s),
        Block::EacRg11 => shared::<16, 4, 16>(size, (4, 4), blocks, out, etc::rg11),
        Block::EacRg11S => shared::<16, 4, 16>(size, (4, 4), blocks, out, etc::rg11s),
        Block::Astc(w, h) => {
            let (bw, bh) = (u32::from(w), u32::from(h));
            each::<16, 4, 144>(size, (w.into(), h.into()), blocks, out, |b, o| {
                astc::decode(b, bw, bh, o);
            });
        }
        Block::Pvrtc2Bpp => pvrtc::decompress(size, 8, blocks, out),
        Block::Pvrtc4Bpp => pvrtc::decompress(size, 4, blocks, out),
    }
}

/// [`each`], with one copy of its code for all the blocks of a size. The rest have a copy each, with `decode` inside it,
/// as they're most of what's decompressed and quick enough for that to matter.
#[inline(never)]
fn shared<const B: usize, const P: usize, const N: usize>(
    size: (usize, usize),
    block: (usize, usize),
    blocks: &[u8],
    out: &mut [u8],
    decode: fn(&[u8; B], &mut [[u8; P]; N]),
) {
    each(size, block, blocks, out, decode);
}

/// Runs `decode` over every block of `B` bytes, putting its pixels of `P` bytes where they go and leaving off those
/// past the right and bottom edges.
#[inline(always)]
fn each<const B: usize, const P: usize, const N: usize>(
    (w, h): (usize, usize),
    (bw, bh): (usize, usize),
    blocks: &[u8],
    out: &mut [u8],
    decode: impl Fn(&[u8; B], &mut [[u8; P]; N]),
) {
    let mut pixels = [[0u8; P]; N];
    let across = w.div_ceil(bw).max(1);
    let out = out.as_chunks_mut::<P>().0;
    let rows = blocks.as_chunks::<B>().0.chunks_exact(across);
    for (row, out) in rows.zip(out.chunks_mut((w * bh).max(1))) {
        let high = (out.len() / w).min(h);
        for (x, block) in row.iter().enumerate() {
            decode(block, &mut pixels);
            let left = x * bw;
            let wide = bw.min(w - left);
            // Whole blocks, nearly all of them, copy a fixed size.
            if wide < 4 || bw != 4 {
                let from = pixels.as_flattened().chunks_exact(bw * P).take(high);
                place(from, wide * P, &mut out.as_flattened_mut()[left * P..], w * P);
                continue;
            }
            for y in 0..high {
                let at = y * w + left;
                if let (Some(to), Some(from)) = (out[at..].first_chunk_mut::<4>(), pixels[y * 4..].first_chunk::<4>()) {
                    *to = *from;
                }
            }
        }
    }
}

/// The first `wide` bytes of each row of a block, put a `row` apart.
#[inline(never)]
fn place<'a>(rows: impl Iterator<Item = &'a [u8]>, wide: usize, out: &mut [u8], row: usize) {
    for (from, to) in rows.zip(out.chunks_mut(row)) {
        to[..wide].copy_from_slice(&from[..wide]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::ASTC_SIZES;

    /// Whatever the bits are, a block decodes to something, at every size that cuts it.
    #[test]
    fn no_block_is_too_strange() {
        let mut all = vec![
            Block::Bc1,
            Block::Bc2,
            Block::Bc3,
            Block::Bc4,
            Block::Bc4S,
            Block::Bc5,
            Block::Bc5S,
            Block::Bc6h,
            Block::Bc6hS,
            Block::Bc7,
            Block::Etc1,
            Block::Etc2,
            Block::Etc2A1,
            Block::Etc2A8,
            Block::EacR11,
            Block::EacR11S,
            Block::EacRg11,
            Block::EacRg11S,
            Block::Pvrtc2Bpp,
            Block::Pvrtc4Bpp,
        ];
        all.extend(ASTC_SIZES.map(|(w, h)| Block::Astc(w, h)));
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        for block in all {
            let (c, s) = block.plain();
            let format = crate::Format::Block(block);
            for (w, h) in [(1, 1), (13, 7), (64, 64)] {
                let n = format.bytes(w, h, 1) as usize;
                let blocks: Vec<u8> = (0..n)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        seed as u8
                    })
                    .collect();
                let mut out = vec![0; (w * h) as usize * c.count() * s.bytes()];
                decompress(block, w, h, &blocks, &mut out);
                assert!(w == 1 || out.iter().any(|&b| b != 0), "{block}");
            }
        }
    }
}
