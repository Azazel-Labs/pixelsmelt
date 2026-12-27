//! Reading numbers out of files, and the rules every reader follows for files that are cut short.
#![allow(dead_code, reason = "which of these are used depends on the features")]

use std::sync::Arc;

use crate::Error;
use crate::error::{Result, bail};

/// A file's bytes, lent or shared: one type for decoders that are built anew for each kind of input they're given.
pub(crate) enum Bytes<'a> {
    Lent(&'a [u8]),
    Shared(Arc<[u8]>),
}

impl AsRef<[u8]> for Bytes<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Lent(b) => b,
            Self::Shared(b) => b,
        }
    }
}

/// Bytes an image may claim over nearly no data: little enough that it's no use as an attack.
pub(crate) const FREE: usize = 1 << 22;

/// `n` bytes at `at`.
pub(crate) fn get(b: &[u8], at: usize, n: usize) -> Result<&[u8]> {
    at.checked_add(n)
        .and_then(|end| b.get(at..end))
        .ok_or_else(Error::short)
}

fn array<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N]> {
    b.get(at..)
        .and_then(|b| b.first_chunk())
        .copied()
        .ok_or_else(Error::short)
}

pub(crate) fn u8_at(b: &[u8], at: usize) -> Result<u8> {
    b.get(at).copied().ok_or_else(Error::short)
}

pub(crate) fn le16(b: &[u8], at: usize) -> Result<u16> {
    array(b, at).map(u16::from_le_bytes)
}

pub(crate) fn le32(b: &[u8], at: usize) -> Result<u32> {
    array(b, at).map(u32::from_le_bytes)
}

pub(crate) fn le64(b: &[u8], at: usize) -> Result<u64> {
    array(b, at).map(u64::from_le_bytes)
}

pub(crate) fn be16(b: &[u8], at: usize) -> Result<u16> {
    array(b, at).map(u16::from_be_bytes)
}

pub(crate) fn be32(b: &[u8], at: usize) -> Result<u32> {
    array(b, at).map(u32::from_be_bytes)
}

/// A size a file claims, as a `usize`. One too large for this machine is one no memory holds.
pub(crate) fn size(v: impl TryInto<usize>) -> usize {
    v.try_into().unwrap_or(usize::MAX)
}

/// The part of `b` from `at` for `n` bytes that is there: shorter, or empty, when the file is.
pub(crate) fn some(b: &[u8], at: usize, n: usize) -> &[u8] {
    let rest = b.get(at..).unwrap_or_default();
    &rest[..rest.len().min(n)]
}

/// Refuses an image of `need` bytes that `have` bytes of data can't make, when the format makes at most `most` bytes
/// out of each. Called before anything is allocated, so a few bytes that claim a huge image cost nothing.
pub(crate) fn can_make(need: usize, have: usize, most: usize) -> Result<()> {
    if need > have.saturating_mul(most).saturating_add(FREE) {
        bail!(Truncated, "{have} bytes of data can't hold the size it claims");
    }
    Ok(())
}

/// `data`, read toward `need` bytes, made exactly that long: cut, or padded with zeros when at least half of it is
/// there (or it's small). Whether it was all there.
pub(crate) fn fill(data: &mut Vec<u8>, need: usize) -> Result<bool> {
    let have = data.len();
    if have < need / 2 && need > FREE || have == 0 && need > 0 {
        return Err(Error::short());
    }
    data.resize(need, 0);
    Ok(have >= need)
}

/// 16-bit samples in big-endian order put into the machine's.
pub(crate) fn be16_to_native(data: &mut [u8]) {
    if cfg!(target_endian = "little") {
        swap::<2>(data);
    }
}

/// Little-endian samples of `bytes` each put into the machine's order.
pub(crate) fn le_to_native(data: &mut [u8], bytes: usize) {
    if cfg!(target_endian = "big") {
        swap_by(data, bytes);
    }
}

/// Samples of `bytes` each, big-endian when `big`, put into the machine's order.
pub(crate) fn to_native(data: &mut [u8], bytes: usize, big: bool) {
    if big != cfg!(target_endian = "big") {
        swap_by(data, bytes);
    }
}

pub(crate) fn swap_by(data: &mut [u8], bytes: usize) {
    match bytes {
        2 => swap::<2>(data),
        4 => swap::<4>(data),
        _ => {}
    }
}

fn swap<const N: usize>(data: &mut [u8]) {
    for v in data.as_chunks_mut::<N>().0 {
        v.reverse();
    }
}

/// A `bits`-wide value scaled to 8 bits.
pub(crate) fn scale8(v: u32, bits: u32) -> u8 {
    match bits {
        0 => 0,
        8 => v as u8,
        9.. => (v >> (bits - 8)) as u8,
        _ => {
            let max = (1u32 << bits) - 1;
            ((v.min(max) * 255 + max / 2) / max) as u8
        }
    }
}

/// A `bits`-wide value scaled to 16 bits.
pub(crate) fn scale16(v: u32, bits: u32) -> u16 {
    match bits {
        0 => 0,
        16 => v as u16,
        17.. => (v >> (bits - 16)) as u16,
        _ => {
            let max = (1u32 << bits) - 1;
            ((v.min(max) * 65535 + max / 2) / max) as u16
        }
    }
}

/// `PackBits`-coded `src` decoded onto `out`, up to `limit` bytes in all.
pub(crate) fn packbits(src: &[u8], out: &mut Vec<u8>, limit: usize) {
    let mut i = 0;
    while i < src.len() && out.len() < limit {
        let n = src[i].cast_signed();
        i += 1;
        let room = limit - out.len();
        if n >= 0 {
            // n + 1 bytes as they are.
            let end = src.len().min(i + usize::from(n.unsigned_abs()) + 1);
            let take = (end - i).min(room);
            out.extend_from_slice(&src[i..i + take]);
            i = end;
        } else if n != -128 {
            // The next byte, 1 - n times.
            let Some(&b) = src.get(i) else { break };
            i += 1;
            let count = usize::from(n.unsigned_abs()) + 1;
            out.resize(out.len() + count.min(room), b);
        }
    }
}

/// The rows of `row` bytes each, in the opposite order.
pub(crate) fn flip(data: &mut [u8], row: usize) {
    let rows = data.len() / row.max(1);
    for y in 0..rows / 2 {
        let (top, bottom) = data.split_at_mut((rows - 1 - y) * row);
        top[y * row..(y + 1) * row].swap_with_slice(&mut bottom[..row]);
    }
}

/// Alpha (the last of `channels` bytes) that's zero everywhere made opaque: a writer that left it unset.
pub(crate) fn opaque_if_clear(data: &mut [u8], channels: usize) {
    if data.chunks_exact(channels).all(|p| p[channels - 1] == 0) {
        for p in data.chunks_exact_mut(channels) {
            p[channels - 1] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_data_is_padded_only_when_half_is_there() {
        let mut v = vec![1; 10];
        assert!(fill(&mut v, 4).unwrap());
        assert_eq!(v, [1; 4]);
        let mut v = vec![1; FREE];
        assert!(!fill(&mut v, FREE * 2).unwrap());
        assert_eq!(v.len(), FREE * 2);
        let mut v = vec![1; FREE];
        assert!(fill(&mut v, FREE * 2 + 2).is_err());
        // Small images pad from little, but not from nothing.
        assert!(!fill(&mut vec![1], 64).unwrap());
        assert!(fill(&mut Vec::new(), 64).is_err());
        assert!(can_make(1 << 30, 100, 1032).is_err());
        assert!(can_make(1 << 30, 1 << 21, 1032).is_ok());
    }

    #[test]
    fn packbits_runs_and_literals() {
        let mut out = Vec::new();
        // 3 literals, a run of 4, a no-op, and a literal cut short by the end.
        packbits(&[2, b'a', b'b', b'c', 0xFD, b'z', 0x80, 5, b'q'], &mut out, 100);
        assert_eq!(out, b"abczzzzq");
        let mut out = Vec::new();
        packbits(&[0xFD, b'z', 2, b'a', b'b', b'c'], &mut out, 6);
        assert_eq!(out, b"zzzzab");
    }

    #[test]
    fn narrow_channels_reach_both_ends() {
        for bits in 1..=8 {
            assert_eq!(scale8(0, bits), 0);
            assert_eq!(scale8((1 << bits) - 1, bits), 255);
        }
        for bits in 1..=16 {
            assert_eq!(scale16((1 << bits) - 1, bits), 65535);
        }
        assert_eq!(scale8(0x1234, 16), 0x12);
    }
}
