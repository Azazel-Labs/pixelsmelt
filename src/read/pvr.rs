//! PVR: version 3, and version 2 before it.

use std::borrow::Cow;

use super::orientation;
use super::texture::{self, Stored, gather, of};
use crate::bytes::{le32, size, some};
use crate::error::{Result, bail, ensure};
use crate::format::ASTC_SIZES;
use crate::load::{Options, Plan};
use crate::{Alpha, Block, Channels, Color, Format, Info, Part, Sample, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    if b.starts_with(b"PVR\x03") { v3(b) } else { v2(b) }
}

fn v3(b: &[u8]) -> Result<Plan<'_>> {
    let word = |i: usize| le32(b, i * 4);
    let flags = word(1)?;
    let format = u64::from(word(2)?) | u64::from(word(3)?) << 32;
    let channel = word(5)?;
    let stored = if format >> 32 == 0 {
        Stored::As(Format::Block(match format {
            0 | 1 => Block::Pvrtc2Bpp,
            2 | 3 => Block::Pvrtc4Bpp,
            4 | 5 => bail!(Unsupported, "PVRTC-II isn't read"),
            6 => Block::Etc1,
            7 => Block::Bc1,
            8 | 9 => Block::Bc2,
            10 | 11 => Block::Bc3,
            12 if channel % 2 == 1 => Block::Bc4S,
            12 => Block::Bc4,
            13 if channel % 2 == 1 => Block::Bc5S,
            13 => Block::Bc5,
            14 if channel == 12 => Block::Bc6hS,
            14 => Block::Bc6h,
            15 => Block::Bc7,
            22 => Block::Etc2,
            23 => Block::Etc2A8,
            24 => Block::Etc2A1,
            25 if channel % 2 == 1 => Block::EacR11S,
            25 => Block::EacR11,
            26 if channel % 2 == 1 => Block::EacRg11S,
            26 => Block::EacRg11,
            27..=40 => {
                let (w, h) = ASTC_SIZES[format as usize - 27];
                Block::Astc(w, h)
            }
            19 => return finish(b, Stored::Rgb9E5, v3_shape(b)?, flags, true),
            _ => bail!(Unsupported, "PowerVR format {format} isn't read"),
        }))
    } else {
        named(format.to_le_bytes(), channel)?
    };
    let mut plan = finish(b, stored, v3_shape(b)?, flags, matches!(format, 8 | 10))?;
    // PVRTC without its alpha.
    if matches!(format, 0 | 2) {
        plan.info.alpha = Alpha::Opaque;
    }
    Ok(plan)
}

fn v3_shape(b: &[u8]) -> Result<Shape> {
    let word = |i: usize| le32(b, i * 4);
    let shape = Shape {
        width: word(7)?,
        height: word(6)?,
        depth: word(8)?.max(1),
        layers: word(9)?.max(1),
        faces: if word(10)? == 6 { 6 } else { 1 },
        ..Shape::flat(1, 1)
    };
    Ok(Shape {
        levels: super::levels(&shape, word(11)?),
        ..shape
    })
}

fn finish(b: &[u8], stored: Stored, shape: Shape, flags: u32, premultiplied: bool) -> Result<Plan<'_>> {
    let format = stored.format();
    let mut info = Info::new(format, shape).stored(stored.name());
    if format.has_alpha() && (flags & 2 != 0 || premultiplied) {
        info.alpha = Alpha::Premultiplied;
    }
    info.color = if le32(b, 16)? == 1 {
        Color::srgb()
    } else {
        Color::linear()
    }
    .declared();
    // Metadata: whose it is, which it is, its size, then itself. The orientation is number 3 of PowerVR's own.
    let extra = size(le32(b, 48)?);
    let mut rest = some(b, 52, extra);
    while let (Ok(key), Ok(n)) = (le32(rest, 4), le32(rest, 8)) {
        if let (true, 3, Some([x, y, ..])) = (rest.starts_with(b"PVR\x03"), key, rest.get(12..)) {
            info.orientation = orientation(*x != 0, *y != 0);
        }
        rest = rest.get(size(n).saturating_add(12)..).unwrap_or_default();
    }
    let start = extra.saturating_add(52);
    Ok(Plan::new(info, move |want| {
        // Largest level first, each with every layer and face.
        let one = |l| size(stored.bytes(shape.level_size(l)));
        let pictures = size(shape.pictures());
        gather(stored, want, b.len().saturating_sub(start), |p: Part| {
            let before = (0..p.level).fold(start, |n, l| n.saturating_add(one(l).saturating_mul(pictures)));
            let index = p.layer as usize * shape.faces as usize + p.face as usize;
            let one = one(p.level);
            Cow::Borrowed(some(b, before.saturating_add(one.saturating_mul(index)), one))
        })
    }))
}

/// A plain format: the channels' letters, then the bits of each.
fn named(name: [u8; 8], channel: u32) -> Result<Stored> {
    let (letters, bits) = name.split_at(4);
    let n = letters.iter().take_while(|&&c| c != 0).count();
    let (letters, bits) = (&letters[..n], &bits[..n]);
    let sample = match (bits.first(), channel) {
        (Some(8), 0 | 2) => Sample::U8,
        (Some(8), 1 | 3) => Sample::S8,
        (Some(16), 4 | 6) => Sample::U16,
        (Some(16), 5 | 7) => Sample::S16,
        (Some(16), 12 | 13) => Sample::F16,
        (Some(32), 12 | 13) => Sample::F32,
        _ => Sample::U8,
    };
    if bits.iter().all(|&v| usize::from(v) == sample.bytes() * 8) {
        match (letters, sample) {
            (b"r" | b"l" | b"i", _) => return Ok(of(1, sample)),
            (b"rg", _) => return Ok(of(2, sample)),
            (b"rgb", _) => return Ok(of(3, sample)),
            (b"rgba", _) => return Ok(of(4, sample)),
            (b"la", _) => return Ok(Stored::As(Format::Plain(Channels::GrayAlpha, sample))),
            (b"a", Sample::U8) => return Ok(texture::A8),
            (b"bgr", Sample::U8) => return Ok(texture::BGR8),
            (b"bgra", Sample::U8) => return Ok(texture::BGRA8),
            (b"argb", Sample::U8) => return Ok(texture::ARGB8),
            (b"abgr", Sample::U8) => return Ok(texture::ABGR8),
            (b"rgbx", Sample::U8) => return Ok(texture::RGBX8),
            (b"bgrx", Sample::U8) => return Ok(texture::BGRX8),
            _ => {}
        }
    }
    match (letters, bits) {
        (b"bgr", [10, 11, 11]) if matches!(channel, 12 | 13) => return Ok(Stored::Rg11B10F),
        (b"ebgr" | b"bgre", _) => return Ok(Stored::Rgb9E5),
        _ => {}
    }
    // Bits in a number of 16 or 32, the first channel highest.
    let total: u32 = bits.iter().map(|&b| u32::from(b)).sum();
    if matches!(total, 16 | 32) && letters.iter().all(|c| b"rgbax".contains(c)) && bits.iter().all(|&b| b < 16) {
        let mut masks = [0; 4];
        let mut left = total;
        for (&c, &b) in letters.iter().zip(bits) {
            left -= u32::from(b);
            if let Some(i) = b"rgba".iter().position(|&l| l == c) {
                masks[i] = ((1 << b) - 1) << left;
            }
        }
        let channels = if masks[3] == 0 { Channels::Rgb } else { Channels::Rgba };
        if masks[..3].iter().all(|&m| m != 0) {
            return Ok(Stored::Bits((total / 8) as u8, channels, masks, "packed channels"));
        }
    }
    bail!(
        Unsupported,
        "pixels of {:?} {bits:?} aren't read",
        letters.escape_ascii().to_string()
    )
}

fn v2(b: &[u8]) -> Result<Plan<'_>> {
    let word = |i: usize| le32(b, i * 4);
    ensure!(
        word(0)? == 52 && b.get(44..48) == Some(b"PVR!"),
        Corrupt,
        "it doesn't start as a PVR does"
    );
    let flags = word(4)?;
    let stored = match flags & 0xFF {
        0x0C | 0x18 => Stored::As(Format::Block(Block::Pvrtc2Bpp)),
        0x0D | 0x19 => Stored::As(Format::Block(Block::Pvrtc4Bpp)),
        0x10 => texture::RGBA4,
        0x11 => texture::RGBA5551,
        0x12 => texture::RGBA8,
        0x13 => texture::RGB565,
        0x15 => texture::RGB8,
        0x16 => texture::R8,
        0x17 => texture::LA8,
        0x1A => texture::BGRA8,
        0x1B => texture::A8,
        0x20 => Stored::As(Format::Block(Block::Bc1)),
        0x21 | 0x22 => Stored::As(Format::Block(Block::Bc2)),
        0x23 | 0x24 => Stored::As(Format::Block(Block::Bc3)),
        0x36 => Stored::As(Format::Block(Block::Etc1)),
        n => bail!(Unsupported, "PowerVR format {n:#04X} isn't read"),
    };
    let mut shape = Shape::flat(word(2)?, word(1)?);
    let surfaces = word(12)?.max(1);
    if flags & 0x1000 != 0 && surfaces == 6 {
        shape.faces = 6;
    } else if flags & 0x4000 != 0 {
        shape.depth = surfaces;
    } else {
        shape.layers = surfaces;
    }
    // This counts the levels after the first.
    shape.levels = super::levels(&shape, word(3)?.saturating_add(1));
    let mut info = Info::new(stored.format(), shape).stored(stored.name());
    info.orientation = orientation(false, flags & 0x1_0000 != 0);
    Ok(Plan::new(info, move |want| {
        // Every level of a face, then the next face.
        let one = |l| size(stored.bytes(shape.level_size(l)));
        let picture = (0..shape.levels).fold(0, |n: usize, l| n.saturating_add(one(l)));
        gather(stored, want, b.len().saturating_sub(52), |p: Part| {
            let index = (p.layer + p.face) as usize;
            let before = (0..p.level).fold(52, |n: usize, l| n.saturating_add(one(l)));
            Cow::Borrowed(some(
                b,
                before.saturating_add(picture.saturating_mul(index)),
                one(p.level),
            ))
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(words: [u32; 13], data: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.extend(data);
        out
    }

    fn v3_file(format: u64, channel: u32, (w, h): (u32, u32), faces: u32, levels: u32, data: &[u8]) -> Vec<u8> {
        let (low, high) = (format as u32, (format >> 32) as u32);
        file(
            [0x0352_5650, 0, low, high, 1, channel, h, w, 1, 1, faces, levels, 0],
            data,
        )
    }

    #[test]
    fn version_3() {
        // Two levels of six faces.
        let blocks: Vec<u8> = (0..12).flat_map(|i| [i; 8]).collect();
        let image = crate::read(&v3_file(7, 0, (4, 4), 6, 2, &blocks), "").unwrap();
        assert!(image.info().is_cube() && image.info().color == Color::srgb().declared());
        assert_eq!(image.format(), Format::Block(Block::Bc1));
        let part = Part {
            face: 3,
            level: 1,
            ..Part::default()
        };
        assert_eq!(image.view(part).unwrap().data, [9; 8]);

        let bgra = u64::from_le_bytes(*b"bgra\x08\x08\x08\x08");
        let image = crate::read(&v3_file(bgra, 0, (1, 1), 1, 1, &[30, 20, 10, 255]), "").unwrap();
        assert_eq!(image.data(), [10, 20, 30, 255]);
        let rgb565 = u64::from_le_bytes(*b"rgb\0\x05\x06\x05\0");
        let image = crate::read(&v3_file(rgb565, 4, (1, 1), 1, 1, &0xF800u16.to_le_bytes()), "").unwrap();
        assert_eq!(image.data(), [255, 0, 0]);
        // Smaller levels still have two blocks each way.
        let image = crate::read(&v3_file(3, 0, (8, 8), 1, 4, &[7; 128]), "").unwrap();
        assert_eq!(image.format(), Format::Block(Block::Pvrtc4Bpp));
        assert!(image.is_whole() && image.info().has_alpha());
        let image = crate::read(&v3_file(2, 0, (8, 8), 1, 1, &[7; 32]), "").unwrap();
        assert!(!image.info().has_alpha());
        assert!(crate::read(&v3_file(5, 0, (8, 8), 1, 1, &[0; 32]), "").is_err());
    }

    #[test]
    fn version_2() {
        let magic = u32::from_le_bytes(*b"PVR!");
        let words = [52, 1, 2, 0, 0x1_0012, 8, 32, 0, 0, 0, 0, magic, 1];
        let image = crate::read(&file(words, &[1, 2, 3, 4, 5, 6, 7, 8]), "").unwrap();
        assert_eq!((image.width(), image.info().orientation), (2, 4));
        assert_eq!(image.data(), [1, 2, 3, 4, 5, 6, 7, 8]);
    }
}
