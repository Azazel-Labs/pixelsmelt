//! Rearranging blocks so they compress better, and putting them back.
//!
//! A run of compressed blocks alternates between unlike things: two colors, then sixteen indices, then two colors.
//! A general compressor such as Zstandard does better when all of the first colors are together, then all of the
//! second, and so on. [`split`] puts them so and [`join`] undoes it, exactly. Nothing is lost.
//!
//! mipple writes KTX2 files this way when asked, naming the levels it did it to under the key [`KEY`].
//! [`read`](crate::read) sees that and undoes it, so nothing has to be done for those. A game that streams the levels
//! itself calls [`join`] after decompressing, straight into the memory it uploads from: `join` allocates nothing.
//!
//! # Layout
//!
//! The length of each stream as a little-endian `u32`, then the streams.
//!
//! | Blocks | Streams |
//! |---|---|
//! | BC1, ETC1, ETC2, ETC2 A1 | bytes 0, 1, 2 and 3 of every block, one stream each, then bytes 4 to 7 |
//! | BC4, EAC R11 | byte 0, byte 1, then bytes 2 to 7 |
//! | BC5, EAC RG11 | the same of both channels: byte 0 of red, of green, byte 1 of red, of green, the rest of red, of green |
//! | BC3, ETC2 with alpha | the alpha half as BC4's, then the color half as BC1's |
//! | BC7 | the six below |
//! | BC2, BC6H, ASTC | whole blocks |
//! | PVRTC | bytes 0 to 3, then bytes 4 to 7 |
//!
//! BC7's are taken apart by field, as its fields aren't on bytes:
//!
//! 1. The mode, or 8 for a block of the reserved one.
//! 2. The partition, or `rotation | selector << 2`, for the modes that have either.
//! 3. The endpoints, a byte for each channel, by subset, then endpoint, then channel. When each endpoint has a low bit
//!    of its own, it's the lowest bit of every channel.
//! 4. Mode 1's low bits, which its endpoints share in pairs: subset 0's in bit 0, subset 1's in bit 1.
//! 5. The index bits as they are in the block, from the first pixel's lowest, filled to a whole byte.
//! 6. Whole blocks of the reserved mode.

use crate::Block;
use crate::block::MODES;
use crate::error::{Result, ensure};

/// The KTX2 key that says which levels are split: a `0` or `1` for each, the largest first.
pub const KEY: &str = "mipple.prep";

/// A piece of every block: where it starts and how long it is.
type Piece = (usize, usize);

/// The streams of each kind of block but BC7, whose layout isn't by the byte.
fn pieces(block: Block) -> Option<&'static [Piece]> {
    const COLOR: &[Piece] = &[(0, 1), (1, 1), (2, 1), (3, 1), (4, 4)];
    const CHANNEL: &[Piece] = &[(0, 1), (1, 1), (2, 6)];
    const TWO: &[Piece] = &[(0, 1), (8, 1), (1, 1), (9, 1), (2, 6), (10, 6)];
    const BOTH: &[Piece] = &[(0, 1), (1, 1), (2, 6), (8, 1), (9, 1), (10, 1), (11, 1), (12, 4)];
    const WHOLE: &[Piece] = &[(0, 16)];
    const HALVES: &[Piece] = &[(0, 4), (4, 4)];
    Some(match block {
        Block::Bc1 | Block::Etc1 | Block::Etc2 | Block::Etc2A1 => COLOR,
        Block::Bc4 | Block::Bc4S | Block::EacR11 | Block::EacR11S => CHANNEL,
        Block::Bc5 | Block::Bc5S | Block::EacRg11 | Block::EacRg11S => TWO,
        Block::Bc3 | Block::Etc2A8 => BOTH,
        Block::Bc2 | Block::Bc6h | Block::Bc6hS | Block::Astc(..) => WHOLE,
        Block::Pvrtc2Bpp | Block::Pvrtc4Bpp => HALVES,
        Block::Bc7 => return None,
    })
}

/// The most bytes [`split`] makes of `len` bytes of blocks.
#[must_use]
pub fn max_len(len: usize) -> usize {
    len.saturating_mul(2).saturating_add(64)
}

/// Rearranges blocks so they compress better. [`join`] undoes it.
///
/// # Errors
///
/// [`Invalid`](crate::ErrorKind::Invalid) when `blocks` isn't a whole number of blocks, or is over 4 GiB.
pub fn split(block: Block, blocks: &[u8]) -> Result<Vec<u8>> {
    let size = block.bytes();
    ensure!(
        blocks.len().is_multiple_of(size),
        Invalid,
        "{} bytes isn't whole blocks",
        blocks.len()
    );
    ensure!(
        u32::try_from(max_len(blocks.len())).is_ok(),
        Invalid,
        "too many blocks to split at once"
    );
    let mut out = Vec::with_capacity(blocks.len() + 32);
    if let Some(pieces) = pieces(block) {
        let count = blocks.len() / size;
        for &(_, n) in pieces {
            out.extend_from_slice(&((n * count) as u32).to_le_bytes());
        }
        for &(at, n) in pieces {
            match n {
                1 => out.extend(blocks.iter().skip(at).step_by(size)),
                _ => blocks
                    .chunks_exact(size)
                    .for_each(|b| out.extend_from_slice(&b[at..at + n])),
            }
        }
    } else {
        let streams = split_bc7(blocks.as_chunks().0);
        for s in &streams {
            out.extend_from_slice(&(s.len() as u32).to_le_bytes());
        }
        for s in &streams {
            out.extend_from_slice(s);
        }
    }
    Ok(out)
}

/// Undoes [`split`], into `out`, which must be as long as the blocks were. Allocates nothing.
///
/// # Errors
///
/// [`Corrupt`](crate::ErrorKind::Corrupt) when `data` isn't what `split` makes of that many blocks.
pub fn join(block: Block, data: &[u8], out: &mut [u8]) -> Result<()> {
    let size = block.bytes();
    let count = out.len() / size;
    ensure!(
        out.len().is_multiple_of(size),
        Invalid,
        "{} bytes isn't whole blocks",
        out.len()
    );
    let Some(pieces) = pieces(block) else {
        let mut streams = [&[][..]; 6];
        take_streams(data, &mut streams)?;
        return join_bc7(streams, out.as_chunks_mut().0);
    };
    let mut streams = [&[][..]; 8];
    let streams = &mut streams[..pieces.len()];
    take_streams(data, streams)?;
    for (s, &(_, n)) in streams.iter().zip(pieces) {
        ensure!(
            s.len() == n * count,
            Corrupt,
            "a split stream of {} bytes, not {}",
            s.len(),
            n * count
        );
    }
    // A stream at a time, but only so many blocks that they stay in the nearest cache until all are.
    const RUN: usize = 1024;
    for (i, run) in out.chunks_mut(RUN * size).enumerate() {
        for (s, &(at, n)) in streams.iter().zip(pieces) {
            let s = &s[i * RUN * n..];
            match (size, n) {
                (8, 1) => put::<8, 1>(run, at, s),
                (8, 4) => put::<8, 4>(run, at, s),
                (8, _) => put::<8, 6>(run, at, s),
                (_, 1) => put::<16, 1>(run, at, s),
                (_, 4) => put::<16, 4>(run, at, s),
                (_, 6) => put::<16, 6>(run, at, s),
                _ => put::<16, 16>(run, at, s),
            }
        }
    }
    Ok(())
}

#[inline(always)]
fn put<const B: usize, const N: usize>(blocks: &mut [u8], at: usize, stream: &[u8]) {
    for (b, s) in blocks.as_chunks_mut::<B>().0.iter_mut().zip(stream.as_chunks::<N>().0) {
        b[at..at + N].copy_from_slice(s);
    }
}

/// Finds the streams in `data`, as many as `out` has room for.
fn take_streams<'a>(data: &'a [u8], out: &mut [&'a [u8]]) -> Result<()> {
    let short = "split blocks whose streams don't fit";
    let (lengths, mut rest) = data.split_at_checked(4 * out.len()).ok_or_else(|| corrupt(short))?;
    for (s, n) in out.iter_mut().zip(lengths.as_chunks::<4>().0) {
        (*s, rest) = rest
            .split_at_checked(u32::from_le_bytes(*n) as usize)
            .ok_or_else(|| corrupt(short))?;
    }
    ensure!(rest.is_empty(), Corrupt, "{} bytes after split blocks", rest.len());
    Ok(())
}

fn corrupt(message: &'static str) -> crate::Error {
    crate::Error::new(crate::ErrorKind::Corrupt, message)
}

fn split_bc7(blocks: &[[u8; 16]]) -> [Vec<u8>; 6] {
    let mut out: [Vec<u8>; 6] = Default::default();
    let [modes, shapes, ends, lows, indices, whole] = &mut out;
    for b in blocks {
        let v = u128::from_le_bytes(*b);
        let mode = b[0].trailing_zeros();
        modes.push(mode as u8);
        let Some(m) = MODES.get(mode as usize) else {
            whole.extend_from_slice(b);
            continue;
        };
        let mut at = mode + 1;
        let mut bits = |n: u8| -> u8 {
            let r = (v >> at) as u8 & ((1u32 << n) - 1) as u8;
            at += u32::from(n);
            r
        };
        if m.partition > 0 {
            shapes.push(bits(m.partition));
        } else if m.rotation > 0 {
            let rotation = bits(m.rotation);
            shapes.push(rotation | bits(m.selector) << 2);
        }
        let channels = m.channels();
        let count = 2 * usize::from(m.subsets);
        let mut e = [0u8; 24];
        for c in 0..channels {
            for k in 0..count {
                e[k * channels + c] = bits(if c == 3 { m.alpha } else { m.color });
            }
        }
        let e = &mut e[..count * channels];
        if m.endpoint_bit {
            for e in e.chunks_exact_mut(channels) {
                let low = bits(1);
                e.iter_mut().for_each(|e| *e = *e << 1 | low);
            }
        }
        ends.extend_from_slice(e);
        if m.pair_bit {
            lows.push(bits(2));
        }
        let n = m.index_bits();
        indices.extend_from_slice(&(v >> (128 - n)).to_le_bytes()[..n.div_ceil(8) as usize]);
    }
    out
}

/// The streams of BC7 yet to be used.
struct Streams<'a> {
    shapes: &'a [u8],
    ends: &'a [u8],
    lows: &'a [u8],
    indices: &'a [u8],
    whole: &'a [u8],
}

fn join_bc7([modes, shapes, ends, lows, indices, whole]: [&[u8]; 6], out: &mut [[u8; 16]]) -> Result<()> {
    ensure!(
        modes.len() == out.len(),
        Corrupt,
        "{} split blocks, not {}",
        modes.len(),
        out.len()
    );
    let mut s = Streams {
        shapes,
        ends,
        lows,
        indices,
        whole,
    };
    for (o, mode) in out.iter_mut().zip(modes) {
        // One copy of the code for each mode, with all its widths fixed.
        let v = match mode {
            0 => join_mode::<0>(&mut s),
            1 => join_mode::<1>(&mut s),
            2 => join_mode::<2>(&mut s),
            3 => join_mode::<3>(&mut s),
            4 => join_mode::<4>(&mut s),
            5 => join_mode::<5>(&mut s),
            6 => join_mode::<6>(&mut s),
            7 => join_mode::<7>(&mut s),
            8 => s
                .whole
                .split_off(..16)
                .and_then(|b| b.first_chunk())
                .map(|b| u128::from_le_bytes(*b)),
            _ => None,
        };
        *o = v
            .ok_or_else(|| corrupt("split blocks whose streams run out"))?
            .to_le_bytes();
    }
    Ok(())
}

/// The next block, of mode `M`, or `None` when a stream has run out.
#[inline(always)]
fn join_mode<const M: usize>(s: &mut Streams<'_>) -> Option<u128> {
    let m = const { MODES[M] };
    let mut v = 1u128 << M;
    let mut at = M as u32 + 1;
    let mut put = |x: u8, n: u8| {
        // Bits that damaged data has where there should be none are dropped.
        v |= u128::from(u32::from(x) & ((1 << n) - 1)) << at;
        at += u32::from(n);
    };
    if m.partition > 0 {
        put(*s.shapes.split_off_first()?, m.partition);
    } else if m.rotation > 0 {
        let shape = *s.shapes.split_off_first()?;
        put(shape, m.rotation);
        put(shape >> 2, m.selector);
    }
    let channels = const { MODES[M].channels() };
    let count = 2 * m.subsets as usize;
    let e = s.ends.split_off(..count * channels)?;
    let low = u8::from(m.endpoint_bit);
    for c in 0..channels {
        for k in 0..count {
            put(e[k * channels + c] >> low, if c == 3 { m.alpha } else { m.color });
        }
    }
    if m.endpoint_bit {
        for k in 0..count {
            put(e[k * channels], 1);
        }
    }
    if m.pair_bit {
        put(*s.lows.split_off_first()?, 2);
    }
    let n = const { MODES[M].index_bits() };
    let bytes = const { MODES[M].index_bits().div_ceil(8) as usize };
    let mut index = [0; 16];
    index[..bytes].copy_from_slice(s.indices.split_off(..bytes)?);
    Some(v | u128::from_le_bytes(index) << (128 - n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect()
    }

    const BLOCKS: [Block; 12] = [
        Block::Bc1,
        Block::Bc2,
        Block::Bc3,
        Block::Bc4,
        Block::Bc5,
        Block::Bc6h,
        Block::Bc7,
        Block::Etc2,
        Block::Etc2A8,
        Block::EacRg11,
        Block::Astc(6, 6),
        Block::Pvrtc4Bpp,
    ];

    #[test]
    fn what_is_split_is_joined() {
        // Enough that BC7 has every mode, the reserved one too, and that there's more than one run.
        let blocks = noise(16 * 5000);
        for block in BLOCKS {
            for blocks in [&blocks[..], &[]] {
                let data = split(block, blocks).unwrap();
                assert!(data.len() <= max_len(blocks.len()));
                let mut out = vec![0; blocks.len()];
                join(block, &data, &mut out).unwrap();
                assert!(out == blocks, "{block}");
            }
        }
    }

    #[test]
    fn damage_is_an_error_or_other_blocks() {
        let blocks = noise(16 * 64);
        for block in BLOCKS {
            let data = split(block, &blocks).unwrap();
            let mut out = vec![0; blocks.len()];
            for n in 0..data.len() {
                assert!(join(block, &data[..n], &mut out).is_err());
            }
            assert!(join(block, &data, &mut out[16..]).is_err());
            for at in 0..data.len() {
                let mut data = data.clone();
                data[at] ^= 0xA5;
                _ = join(block, &data, &mut out);
            }
        }
    }
}
