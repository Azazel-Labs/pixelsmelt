//! Windows and OS/2 bitmaps: 1 to 32 bits a pixel, with palettes, masks, run lengths, or a PNG or JPEG inside. Icons
//! hold bitmaps too, with half the height a mask.

use super::texture::{self, Stored};
use crate::bytes::{can_make, flip, get, le16, le32, opaque_if_clear, size, some};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Channels, Color, Format, Info, Kind, Shape, Transfer};

pub(super) fn plan(b: &[u8], options: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(b"BM"), Corrupt, "it doesn't start as a bitmap does");
    let header = le32(b, 14)?;
    // A PNG or JPEG in a bitmap's clothes.
    if (40..64).contains(&header)
        && let how @ (4 | 5) = le32(b, 30)?
    {
        let (at, n) = (size(le32(b, 10)?), size(le32(b, 34)?));
        let inside = some(b, at, if n == 0 { usize::MAX } else { n });
        let mut plan = super::plan(if how == 4 { Kind::Jpeg } else { Kind::Png }, inside, options)?;
        plan.info.stored = format!("{}, {}", if how == 4 { "JPEG" } else { "PNG" }, plan.info.stored).into();
        return Ok(plan);
    }
    dib(&b[14..], Some(size(le32(b, 10)?).saturating_sub(14)))
}

/// How a bitmap's pixels are coded.
enum Coded<'a> {
    /// Numbers of this many bits, of colors in this table.
    Palette(u32, &'a [u8], usize),
    /// The same, in runs.
    Runs(u32, &'a [u8], usize),
    Colors(Stored),
}

/// A bitmap from its header on. Its pixels are at `at`, or for an icon right after its colors.
pub(super) fn dib(b: &[u8], at: Option<usize>) -> Result<Plan<'_>> {
    let icon = at.is_none();
    let header = size(le32(b, 0)?);
    let old = header == 12;
    let (w, h, bits, compression, used) = if old {
        (u32::from(le16(b, 4)?), i64::from(le16(b, 6)?), le16(b, 10)?, 0, 0)
    } else {
        ensure!(header >= 16, Corrupt, "a header of {header} bytes");
        let more = |at, least| if header >= least { le32(b, at) } else { Ok(0) };
        let w = u32::try_from(le32(b, 4)?.cast_signed()).unwrap_or(0);
        (
            w,
            i64::from(le32(b, 8)?.cast_signed()),
            le16(b, 14)?,
            more(16, 20)?,
            more(32, 36)?,
        )
    };
    let bits = u32::from(bits);
    // A height below zero means the top row is first.
    let from_top = h < 0;
    let mut h = h.unsigned_abs() as u32;
    if icon {
        h /= 2;
    }
    ensure!(w > 0 && h > 0, Empty, "it has no pixels");
    // In an OS/2 bitmap, 3 is for fax codes.
    ensure!(
        header != 64 || compression != 3,
        Unsupported,
        "OS/2's Huffman coding isn't read"
    );

    // Masks come after the smallest header, or are part of a longer one, in the same place.
    let masks = match compression {
        3 if header == 40 => 12,
        6 if header == 40 => 16,
        _ => 0,
    };
    let after = header.saturating_add(masks);
    let entry = if old { 3 } else { 4 };
    let table = if bits <= 8 {
        let n = if used == 0 { 1 << bits } else { size(used).min(256) };
        some(b, after, n * entry)
    } else {
        &[]
    };
    // Colors a true-color bitmap suggests for old displays are in the way too.
    let end = after.saturating_add(if bits <= 8 {
        table.len()
    } else {
        size(used).saturating_mul(4)
    });
    let data = b.get(at.unwrap_or(end)..).unwrap_or_default();

    let coded = match (compression, bits) {
        (0, 1 | 2 | 4 | 8) => Coded::Palette(bits, table, entry),
        (1, 8) | (2, 4) => Coded::Runs(bits, table, entry),
        (0, 16) => Coded::Colors(texture::XRGB1555),
        (0, 24) => Coded::Colors(texture::BGR8),
        (0, 32) => Coded::Colors(texture::BGRA8),
        (3 | 6, 16 | 32) => {
            let alpha = if header >= 56 || compression == 6 {
                le32(b, 52)?
            } else {
                0
            };
            Coded::Colors(masked(bits, [le32(b, 40)?, le32(b, 44)?, le32(b, 48)?, alpha]))
        }
        _ => bail!(
            Unsupported,
            "{bits} bits a pixel with compression {compression} aren't read"
        ),
    };
    let (format, stored) = match &coded {
        Coded::Palette(..) if icon => (Format::RGBA8, format!("{bits}-bit palette")),
        Coded::Palette(..) => (Format::RGB8, format!("{bits}-bit palette")),
        // Runs can leave pixels out.
        Coded::Runs(..) => (Format::RGBA8, format!("{bits}-bit palette, runs")),
        Coded::Colors(s) => match s.format() {
            Format::RGB8 if icon => (Format::RGBA8, s.name().into_owned()),
            f => (f, s.name().into_owned()),
        },
    };
    let mut info = Info::new(format, Shape::flat(w, h)).stored(stored);
    info.color = color(b, header);

    Ok(Plan::new(info, move |_| {
        let (w, h) = (w as usize, h as usize);
        let need = w * h * format.unit_bytes();
        let row = (w * bits as usize).div_ceil(32) * 4;
        let runs = matches!(coded, Coded::Runs(..));
        // Two bytes make 255 pixels, or skip over many more. Without runs it's by the pixels that come out, as 8 of them
        // may be in one byte, and at least half of them have to be there.
        can_make(need, data.len(), if runs { 1024 } else { 64 / bits as usize })?;
        let mut whole = runs || data.len() >= row * h;
        ensure!(!data.is_empty(), Truncated, "the file is cut short");
        let mut out = Vec::with_capacity(need);
        // Rows cut short are zero, not whatever color that would be.
        let rows = |out: &mut Vec<u8>, each: &mut dyn FnMut(&[u8], &mut Vec<u8>)| {
            for r in data[..data.len().min(row * h)].chunks_exact(row) {
                each(r, out);
            }
        };
        match &coded {
            Coded::Palette(bits, table, entry) => {
                let colors = colors(table, *entry);
                let n = format.unit_bytes();
                rows(&mut out, &mut |r, out| {
                    super::numbers(r, *bits, w, |i| out.extend_from_slice(&colors[usize::from(i)][..n]));
                });
            }
            Coded::Runs(bits, table, entry) => {
                out.resize(need, 0);
                whole = unpack(data, w, h, *bits == 4, &colors(table, *entry), &mut out);
            }
            Coded::Colors(stored) => {
                let across = w * bits as usize / 8;
                rows(&mut out, &mut |r, out| stored.read(&r[..across], out));
                if stored.format() == Format::RGB8 && format == Format::RGBA8 {
                    out = out.as_chunks().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect();
                }
            }
        }
        out.resize(need, 0);
        if !from_top {
            flip(&mut out, w * format.unit_bytes());
        }
        if icon {
            mask(&mut out, some(data, row * h, usize::MAX), w, h, bits);
        } else if format == Format::RGBA8 && matches!(coded, Coded::Colors(_)) {
            // The fourth byte is often never set.
            opaque_if_clear(&mut out, 4);
        }
        Ok(Pixels { data: out, whole })
    }))
}

fn masked(bits: u32, [r, g, b, a]: [u32; 4]) -> Stored {
    let c = if a == 0 { Channels::Rgb } else { Channels::Rgba };
    match (bits, [r, g, b, a]) {
        (32, [0xFF_0000, 0xFF00, 0xFF, 0]) => texture::BGRX8,
        (32, [0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000]) => texture::BGRA8,
        (32, [0xFF, 0xFF00, 0xFF_0000, 0xFF00_0000]) => texture::RGBA8,
        (16, [0xF800, 0x7E0, 0x1F, 0]) => texture::RGB565,
        _ => Stored::Bits((bits / 8) as u8, c, [r, g, b, a], "packed channels"),
    }
}

/// What a long header says of the colors.
fn color(b: &[u8], header: usize) -> Color {
    let mut color = Color::srgb();
    if header < 108 {
        return color;
    }
    match le32(b, 56) {
        // "sRGB" and "Win ", which is the same.
        Ok(0x7352_4742 | 0x5769_6E20) => return color.declared(),
        // "MBED": a profile in the file.
        Ok(0x4D42_4544) if header >= 124 => {
            if let (Ok(at), Ok(n)) = (le32(b, 112), le32(b, 116))
                && let Ok(icc) = get(b, size(at), size(n))
            {
                color.icc = Some(icc.to_vec());
                return color.declared();
            }
        }
        // Its own gamma, in 16.16.
        Ok(0) => {
            if let Ok(g) = le32(b, 100)
                && g > 0
            {
                color.transfer = Transfer::Gamma(g as f32 / 65536.0);
                return color.declared();
            }
        }
        _ => {}
    }
    color
}

fn colors(table: &[u8], entry: usize) -> [[u8; 4]; 256] {
    let mut out = [[0, 0, 0, 255]; 256];
    for (o, c) in out.iter_mut().zip(table.chunks_exact(entry)) {
        *o = [c[2], c[1], c[0], 255];
    }
    out
}

/// Runs of numbers onto rows from the bottom up, which `out` has the first of first. Whether the coding got to its end.
fn unpack(data: &[u8], w: usize, h: usize, four: bool, colors: &[[u8; 4]; 256], out: &mut [u8]) -> bool {
    let out = out.as_chunks_mut::<4>().0;
    let (mut x, mut y, mut i) = (0usize, 0usize, 0usize);
    // The kth number in some bytes.
    let nth = |b: &[u8], k: usize| if four { b[k / 2] >> (4 - k % 2 * 4) & 15 } else { b[k] };
    while y < h {
        let Some(&[count, value]) = data.get(i..i + 2).and_then(|d| d.first_chunk()) else {
            return false;
        };
        i += 2;
        let row = &mut out[y * w..(y + 1) * w];
        if count > 0 {
            let pair = if four { [value, value] } else { [value; 2] };
            for (k, o) in row.iter_mut().skip(x).take(count.into()).enumerate() {
                *o = colors[usize::from(nth(&pair, k % 2))];
            }
            x += usize::from(count);
            continue;
        }
        match value {
            0 => (x, y) = (0, y + 1),
            1 => return true,
            2 => {
                let Some(d) = data.get(i..i + 2) else { return false };
                i += 2;
                x += usize::from(d[0]);
                y += usize::from(d[1]);
            }
            n => {
                // This many as they are, in whole pairs of bytes.
                let n = usize::from(n);
                let len = if four { n.div_ceil(2) } else { n };
                let Some(src) = data.get(i..i + len) else { return false };
                for (k, o) in row.iter_mut().skip(x).take(n).enumerate() {
                    *o = colors[usize::from(nth(src, k))];
                }
                x += n;
                i += len.next_multiple_of(2);
            }
        }
    }
    true
}

/// An icon's second half: a bit a pixel, set where it's clear. An icon with alpha of its own doesn't need it.
fn mask(out: &mut [u8], bits: &[u8], w: usize, h: usize, depth: u32) {
    let px = out.as_chunks_mut::<4>().0;
    if depth == 32 && px.iter().any(|p| p[3] != 0) {
        return;
    }
    for p in px.iter_mut() {
        p[3] = 255;
    }
    let row = w.div_ceil(32) * 4;
    for (r, out) in bits.chunks_exact(row).zip(px.chunks_exact_mut(w).rev()).take(h) {
        for (x, p) in out.iter_mut().enumerate() {
            if r[x / 8] & 0x80 >> (x % 8) != 0 {
                p[3] = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    /// A bitmap with a header of `header` bytes, then `extra` and the pixels.
    fn bmp(header: u32, (w, h): (i32, i32), bits: u16, compression: u32, extra: &[u8], data: &[u8]) -> Vec<u8> {
        let mut b = b"BM".to_vec();
        b.extend([0; 12]);
        b.extend(header.to_le_bytes());
        b.extend(w.to_le_bytes());
        b.extend(h.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(bits.to_le_bytes());
        b.extend(compression.to_le_bytes());
        b.resize(14 + header as usize, 0);
        b.extend(extra);
        let at = b.len() as u32;
        b[10..14].copy_from_slice(&at.to_le_bytes());
        b.extend(data);
        b
    }

    fn read(b: &[u8]) -> Image {
        crate::read(b, "").unwrap()
    }

    #[test]
    fn colors_of_every_size() {
        // Each row is 3 bytes and one to pad it, the bottom one first.
        let image = read(&bmp(40, (1, 2), 24, 0, &[], &[255, 0, 0, 0, 0, 0, 255, 0]));
        assert_eq!(
            (image.format(), image.data()),
            (Format::RGB8, &[255, 0, 0, 0, 0, 255][..])
        );
        let image = read(&bmp(40, (1, -2), 24, 0, &[], &[255, 0, 0, 0, 0, 0, 255, 0]));
        assert_eq!(image.data(), [0, 0, 255, 255, 0, 0]);
        let image = read(&bmp(40, (2, 1), 16, 0, &[], &[0x00, 0x7C, 0x1F, 0x00]));
        assert_eq!(image.data(), [255, 0, 0, 0, 0, 255]);
        // The fourth byte is alpha, unless it's zero throughout.
        let image = read(&bmp(40, (2, 1), 32, 0, &[], &[1, 2, 3, 0, 4, 5, 6, 0]));
        assert_eq!(image.data(), [3, 2, 1, 255, 6, 5, 4, 255]);
        let image = read(&bmp(40, (2, 1), 32, 0, &[], &[1, 2, 3, 10, 4, 5, 6, 0]));
        assert_eq!(image.data(), [3, 2, 1, 10, 6, 5, 4, 0]);
        let words = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>();
        let image = read(&bmp(
            40,
            (1, 1),
            16,
            3,
            &words(&[0xF800, 0x7E0, 0x1F]),
            &[0xE0, 0x07, 0, 0],
        ));
        assert_eq!(image.data(), [0, 255, 0]);
        let mut b = bmp(124, (1, 1), 32, 3, &[], &[1, 2, 3, 128]);
        b[54..70].copy_from_slice(&words(&[0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000]));
        assert_eq!(read(&b).data(), [3, 2, 1, 128]);
    }

    #[test]
    fn palettes_and_runs() {
        // Nine pixels of a bit each.
        let image = read(&bmp(
            40,
            (9, 1),
            1,
            0,
            &[0, 0, 0, 0, 255, 255, 255, 0],
            &[0b1000_0001, 0b1000_0000, 0, 0],
        ));
        let white: Vec<bool> = image.data().chunks(3).map(|p| p[0] == 255).collect();
        assert_eq!(white, [true, false, false, false, false, false, false, true, true]);
        let colors = [0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0];
        // 4 by 2: three red, the end of the row, one skipped, then three as they are.
        let data = [3, 0, 0, 0, 0, 2, 1, 0, 0, 3, 1, 2, 0, 0, 0, 1];
        let image = read(&bmp(40, (4, 2), 8, 1, &colors, &data));
        assert!(image.is_whole());
        assert_eq!(
            image.data()[..16],
            [0, 0, 0, 0, 0, 255, 0, 255, 0, 0, 255, 255, 255, 0, 0, 255]
        );
        assert_eq!(
            image.data()[16..],
            [255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0]
        );
        // 4 bits: a run that alternates.
        let image = read(&bmp(40, (3, 1), 4, 2, &colors, &[3, 0x12, 0, 1]));
        assert_eq!(image.data(), [0, 255, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255]);
        // An OS/2 header, whose colors take 3 bytes.
        let mut b = b"BM".to_vec();
        b.extend([
            0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 12, 0, 0, 0, 2, 0, 1, 0, 1, 0, 4, 0, 0, 0, 200, 0, 100, 0,
        ]);
        b.extend([0x10, 0, 0, 0]);
        assert_eq!(read(&b).data(), [0, 100, 0, 200, 0, 0]);
    }

    #[test]
    fn files_cut_short() {
        let image = read(&bmp(40, (1, -2), 24, 0, &[], &[255, 0, 0, 0, 0]));
        assert!(!image.is_whole());
        assert_eq!(image.data(), [0, 0, 255, 0, 0, 0]);
        assert!(crate::read(&bmp(40, (16000, 16000), 24, 0, &[], &[1; 100]), "").is_err());
        // At 8 pixels a byte this packs into 4 MB, but what comes out doesn't.
        assert!(crate::read(&bmp(40, (16000, 2000), 1, 0, &[0; 8], &[0xAA; 8]), "").is_err());
        // Half of one is enough.
        let half = read(&bmp(40, (16000, 4000), 1, 0, &[0; 8], &vec![0xAA; 4_000_000]));
        assert!(!half.is_whole());
        assert!(crate::read(&bmp(40, (16000, 16000), 8, 1, &[0; 8], &[0, 2, 255, 255, 1, 0]), "").is_err());
    }
}
