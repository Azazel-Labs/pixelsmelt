//! PCX: bits in planes, and a palette in the header or at the end.

use super::numbers;
use crate::bytes::{can_make, fill, get, le16, size};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let head = get(b, 0, 128)?;
    ensure!(head[0] == 10 && head[2] <= 1, Corrupt, "it doesn't start as a PCX does");
    let runs = head[2] == 1;
    let bits = head[3];
    let side = |from: u16, to: u16| u32::from(to).checked_sub(from.into()).map(|n| n + 1);
    let (Some(w), Some(h)) = (side(le16(b, 4)?, le16(b, 8)?), side(le16(b, 6)?, le16(b, 10)?)) else {
        bail!(Corrupt, "its right is left of its left");
    };
    let planes = usize::from(head[65]);
    let line = usize::from(le16(b, 66)?);
    ensure!(
        line * 8 >= w as usize * usize::from(bits),
        Corrupt,
        "rows of {line} bytes are too short"
    );

    // 256 colors after a 12, at the end.
    let last = b.len().checked_sub(769).filter(|&at| at >= 128 && b[at] == 12);
    let (format, stored) = match (bits, planes) {
        (8, 1) if last.is_some() => (Format::RGB8, "8-bit palette".to_owned()),
        (8, 1) => (Format::GRAY8, "8-bit gray".to_owned()),
        (8, 3) => (Format::RGB8, "8-bit RGB".to_owned()),
        (8, 4) => (Format::RGBA8, "8-bit RGBA".to_owned()),
        (1, 1) => (Format::GRAY8, "1-bit gray".to_owned()),
        (1, 2..=4) | (2 | 4, 1) => (Format::RGB8, format!("{}-bit palette", usize::from(bits) * planes)),
        _ => bail!(Unsupported, "{bits}-bit pixels in {planes} planes aren't read"),
    };
    let colors = last
        .filter(|_| (bits, planes) == (8, 1))
        .map_or(&b[16..64], |at| &b[at + 1..]);
    // The palette isn't pixels.
    let data = &b[128..last.unwrap_or(b.len())];
    Ok(Plan::new(
        Info::new(format, Shape::flat(w, h)).stored(stored),
        move |want| {
            let row = line * planes;
            let need = row * h as usize;
            can_make(need.max(size(want.bytes(format))), data.len(), 256)?;
            let mut raw = Vec::with_capacity(need);
            if runs {
                unpack(data, need, &mut raw);
            } else {
                raw.extend_from_slice(&data[..data.len().min(need)]);
            }
            let whole = fill(&mut raw, need)?;
            let w = w as usize;
            let mut out = Vec::with_capacity(size(want.bytes(format)));
            let mut indices = vec![0u8; w];
            for row in raw.chunks_exact(row) {
                let plane = |p: usize| &row[p * line..][..line];
                if bits == 8 && planes == 1 && format == Format::GRAY8 {
                    out.extend_from_slice(&plane(0)[..w]);
                    continue;
                }
                if bits == 8 && planes > 1 {
                    for x in 0..w {
                        out.extend((0..planes).map(|p| row[p * line + x]));
                    }
                    continue;
                }
                if (bits, planes) == (1, 1) {
                    numbers(plane(0), 1, w, |v| out.push(v * 255));
                    continue;
                }
                // The rest are numbers of colors.
                // A plane has a bit of each, or all of them.
                indices.fill(0);
                for p in 0..planes {
                    let mut x = 0;
                    numbers(plane(p), bits.into(), w, |v| {
                        indices[x] |= v << p;
                        x += 1;
                    });
                }
                for &n in &indices {
                    let at = usize::from(n) * 3;
                    out.extend_from_slice(colors.get(at..at + 3).unwrap_or(&[0; 3]));
                }
            }
            Ok(Pixels { data: out, whole })
        },
    ))
}

/// Bytes, each by itself or after one that says how many times.
fn unpack(data: &[u8], need: usize, out: &mut Vec<u8>) {
    let mut data = data.iter();
    while out.len() < need {
        let Some(&b) = data.next() else { return };
        if b < 0xC0 {
            out.push(b);
        } else {
            let Some(&v) = data.next() else { return };
            let n = usize::from(b & 0x3F).min(need - out.len());
            out.resize(out.len() + n, v);
        }
    }
}

#[cfg(test)]
mod tests {
    fn header(bits: u8, planes: u8, (w, h): (u16, u16), line: u16) -> Vec<u8> {
        let mut b = vec![0u8; 128];
        b[..4].copy_from_slice(&[10, 5, 1, bits]);
        b[8..10].copy_from_slice(&(w - 1).to_le_bytes());
        b[10..12].copy_from_slice(&(h - 1).to_le_bytes());
        b[65] = planes;
        b[66..68].copy_from_slice(&line.to_le_bytes());
        b
    }

    #[test]
    fn palettes_and_planes() {
        // Three of color 1, then color 2, of 256 at the end.
        let mut b = header(8, 1, (4, 1), 4);
        b.extend([0xC3, 1, 2, 12]);
        let at = b.len();
        b.resize(at + 768, 0);
        b[at + 3..at + 9].copy_from_slice(&[200, 100, 50, 1, 2, 3]);
        let image = crate::read(&b, "").unwrap();
        assert_eq!(image.data(), [200, 100, 50, 200, 100, 50, 200, 100, 50, 1, 2, 3]);
        // Red, green and blue apart, each row padded.
        let mut b = header(8, 3, (1, 1), 2);
        b.extend([10, 11, 20, 21, 30, 31]);
        assert_eq!(crate::read(&b, "").unwrap().data(), [10, 20, 30]);
        // Sixteen colors in four planes of bits.
        let mut b = header(1, 4, (1, 1), 2);
        b[31..34].copy_from_slice(&[9, 8, 7]);
        b.extend([0x80, 0, 0, 0, 0x80, 0, 0, 0]);
        assert_eq!(crate::read(&b, "").unwrap().data(), [9, 8, 7]);
        assert!(crate::read(&b[..100], "").is_err());
    }
}
