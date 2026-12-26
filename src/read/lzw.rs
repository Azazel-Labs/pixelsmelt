//! LZW, as GIF and TIFF use it. It's our own, written for Ruin, because it's faster than the crates there are: what a
//! code stands for is always somewhere in what's been written already, so its table only has places there.

/// Where each code's word is in the output, and how long it is.
pub(super) type Words = [(u32, u32); 4096];

/// Codes that start at `bits` + 1 bits, made into up to `need` bytes at the start of `out`. How many were made; there
/// are fewer when the codes end or go wrong. `out` only grows as far as the codes could fill it.
///
/// GIF's codes start at a byte's low bits. `TIFF`'s start at its high ones, and get wider one code sooner.
pub(super) fn unpack<const TIFF: bool>(
    data: &[u8],
    bits: u32,
    need: usize,
    words: &mut Words,
    out: &mut Vec<u8>,
) -> usize {
    // A code stands for 4096 bytes at most, so there's no room for more than this whatever the file says.
    let most = (data.len() * 8 / (bits as usize + 1)).saturating_mul(4096);
    let need = need.min(most);
    if out.len() < need {
        out.resize(need, 0);
    }
    let out = &mut out[..need];
    if !(1..=11).contains(&bits) {
        return 0;
    }
    let early = usize::from(TIFF);
    let clear = 1usize << bits;
    let (mut next, mut width) = (clear + 2, bits + 1);
    let mut before: Option<(usize, usize)> = None;
    // `n` bits not yet used: the low ones of `buf`, or for TIFF the high ones.
    let (mut buf, mut n, mut pos, mut at) = (0u64, 0u32, 0usize, 0usize);
    while at < need {
        if n < width {
            if let Some(word) = data.get(pos..).and_then(|d| d.first_chunk()) {
                buf |= if TIFF {
                    u64::from(u32::from_be_bytes(*word)) << (32 - n)
                } else {
                    u64::from(u32::from_le_bytes(*word)) << n
                };
                pos += 4;
                n += 32;
            } else {
                while pos < data.len() {
                    buf |= u64::from(data[pos]) << if TIFF { 56 - n } else { n };
                    pos += 1;
                    n += 8;
                }
                if n < width {
                    return at;
                }
            }
        }
        let code = if TIFF {
            let code = buf >> (64 - width);
            buf <<= width;
            code as usize
        } else {
            let code = buf & ((1 << width) - 1);
            buf >>= width;
            code as usize
        };
        n -= width;
        if code == clear {
            (next, width, before) = (clear + 2, bits + 1, None);
            continue;
        }
        if code == clear + 1 {
            return at;
        }
        // The code this one makes: the last one's word, and the byte after it, which is this one's first.
        if let Some((from, len)) = before
            && next < 4096
        {
            words[next] = (from as u32, len as u32 + 1);
            next += 1;
            if next + early == 1 << width && width < 12 {
                width += 1;
            }
        }
        let start = at;
        if code < clear {
            out[at] = code as u8;
            at += 1;
        } else if code < next && code > clear + 1 {
            let (from, len) = (words[code].0 as usize, (words[code].1 as usize).min(need - at));
            if from + len <= at {
                if len <= 8 && at + 8 <= need && from + 8 <= at {
                    out.copy_within(from..from + 8, at);
                } else {
                    out.copy_within(from..from + len, at);
                }
            } else {
                // The word being made: its last byte is its first.
                out.copy_within(from..at, at);
                for i in at - from..len {
                    out[at + i] = out[from + i];
                }
            }
            at += len;
        } else {
            return at;
        }
        before = Some((start, at - start));
    }
    at
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;

    use super::*;

    /// `data` coded, beginning another table when one is full, or else (`full` false) keeping to the words it has.
    pub(in crate::read) fn pack<const TIFF: bool>(data: &[u8], bits: u32, full: bool) -> Vec<u8> {
        let clear = 1usize << bits;
        let early = usize::from(TIFF);
        let (mut out, mut buf, mut n) = (Vec::new(), 0u32, 0);
        let mut put = |code: usize, width: u32| {
            if TIFF {
                buf |= (code as u32) << (32 - n - width);
            } else {
                buf |= (code as u32) << n;
            }
            n += width;
            while n >= 8 {
                out.push(if TIFF { (buf >> 24) as u8 } else { buf as u8 });
                buf = if TIFF { buf << 8 } else { buf >> 8 };
                n -= 8;
            }
        };
        let mut words = HashMap::new();
        let (mut next, mut width) = (clear + 2, bits + 1);
        put(clear, width);
        let mut word = usize::from(data[0]);
        for &d in &data[1..] {
            if let Some(&longer) = words.get(&(word, d)) {
                word = longer;
                continue;
            }
            put(word, width);
            // The reader has the word before this one, so it's a code behind.
            if next + early == 1 << width && width < 12 {
                width += 1;
            }
            if next < 4096 - early {
                words.insert((word, d), next);
                next += 1;
            } else if full {
                put(clear, width);
                words.clear();
                (next, width) = (clear + 2, bits + 1);
            }
            word = usize::from(d);
        }
        put(word, width);
        if next + early == 1 << width && width < 12 {
            width += 1;
        }
        put(clear + 1, width);
        put(0, 7);
        out
    }

    #[test]
    fn there_and_back() {
        let mut seed = 0x9E37_79B9u32;
        let mut data: Vec<u8> = (0..20_000u32).map(|i| (i / 7 % 4) as u8).collect();
        data.extend((0..20_000).map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 16) as u8 & 3
        }));
        data.extend([3; 30_000]);
        let mut words = Box::new([(0, 0); 4096]);
        for (bits, full) in [(2, true), (2, false), (8, true)] {
            for tiff in [false, true] {
                let coded = if tiff {
                    pack::<true>(&data, bits, full)
                } else {
                    pack::<false>(&data, bits, full)
                };
                let mut read = |b: &[u8], need| {
                    let mut out = Vec::new();
                    let n = if tiff {
                        unpack::<true>(b, bits, need, &mut words, &mut out)
                    } else {
                        unpack::<false>(b, bits, need, &mut words, &mut out)
                    };
                    out.truncate(n);
                    out
                };
                assert!(read(&coded, data.len()) == data, "{bits} {full} {tiff}");
                assert!(read(&coded, usize::MAX) == data);
                assert_eq!(read(&coded, 1000), data[..1000]);
                let half = read(&coded[..coded.len() / 2], data.len());
                assert!(half.len() > 1000 && data.starts_with(&half));
            }
        }
        for bits in 0..13 {
            let mut out = Vec::new();
            unpack::<true>(&[0xFF; 64], bits, 1 << 20, &mut words, &mut out);
            unpack::<false>(&[0xFF; 64], bits, 1 << 20, &mut words, &mut out);
        }
    }
}
