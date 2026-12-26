//! DDS: every block format, the plain ones in use, mipmaps, arrays, cube maps and volumes.

use std::borrow::Cow;

use super::texture::{self, FULL, Stored, gather, of, of_dxgi};
use crate::bytes::{le32, size, some};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Plan};
use crate::{Alpha, Block, Channels, Color, Format, Info, Sample, Shape, Transfer};

const CUBE: u32 = 0x200;
const VOLUME: u32 = 0x20_0000;

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(b"DDS "), Corrupt, "it doesn't start as a DDS does");
    let word = |i: usize| le32(b, i * 4);
    let caps2 = word(28)?;
    let mut shape = Shape::flat(word(4)?, word(3)?);
    let mut start = 128;
    let mut alpha = None;
    let mut srgb = None;
    let stored;
    if word(21)? == u32::from_le_bytes(*b"DX10") && word(20)? & 4 != 0 {
        let (dxgi, dimension, misc, array, misc2) = (word(32)?, word(33)?, word(34)?, word(35)?, word(36)?);
        start = 148;
        let Some((s, curve)) = of_dxgi(dxgi) else {
            bail!(Unsupported, "DXGI format {dxgi} isn't read");
        };
        stored = s;
        srgb = curve.then_some(true);
        shape.layers = array.max(1);
        if dimension == 4 {
            shape.depth = word(6)?.max(1);
        } else if misc & 4 != 0 {
            shape.faces = 6;
        }
        alpha = match misc2 & 7 {
            1 => Some(Alpha::Straight),
            2 => Some(Alpha::Premultiplied),
            3 => Some(Alpha::Opaque),
            _ => None,
        };
    } else {
        stored = legacy(b, &mut alpha)?;
        if caps2 & VOLUME != 0 {
            shape.depth = word(6)?.max(1);
        } else if caps2 & CUBE != 0 {
            // A bit for each face there is. Without them all it isn't a cube, only its sides.
            match (caps2 >> 10 & 63).count_ones() {
                0 | 6 => shape.faces = 6,
                n => shape.layers = n,
            }
        }
    }
    shape.levels = super::levels(&shape, word(7)?);
    ensure!(shape.width > 0 && shape.height > 0, Empty, "it has no pixels");

    let format = stored.format();
    let mut info = Info::new(format, shape).stored(stored.name());
    if format.has_alpha() {
        info.alpha = alpha.unwrap_or(Alpha::Straight);
    }
    if srgb == Some(true) {
        info.color = Color::srgb().declared();
    } else if format.is_hdr() {
        info.color = Color {
            transfer: Transfer::Linear,
            ..info.color.declared()
        };
    }
    let file = Shape { ..shape };
    Ok(Plan::new(info, move |want| {
        let level = |l| stored.bytes(file.level_size(l));
        let picture: u64 = (0..file.levels).map(level).sum();
        gather(stored, want, b.len().saturating_sub(start), |p| {
            let index = u64::from(p.layer) * u64::from(file.faces) + u64::from(p.face);
            let before: u64 = (0..p.level).map(level).sum();
            let at = index.saturating_mul(picture).saturating_add(before);
            Cow::Borrowed(some(b, size(at).saturating_add(start), size(level(p.level))))
        })
    }))
}

/// The format of a file from before DXGI's numbers: a name of four letters, one of Direct3D 9's numbers, or masks.
fn legacy(b: &[u8], alpha: &mut Option<Alpha>) -> Result<Stored> {
    let flags = le32(b, 80)?;
    let name = le32(b, 84)?;
    let bits = le32(b, 88)?;
    let masks = [le32(b, 92)?, le32(b, 96)?, le32(b, 100)?, le32(b, 104)?];
    if flags & 4 != 0 {
        let block = match &name.to_le_bytes() {
            b"DXT1" => Block::Bc1,
            b"DXT2" | b"DXT3" => Block::Bc2,
            b"DXT4" | b"DXT5" | b"RXGB" => Block::Bc3,
            b"ATI1" | b"BC4U" => Block::Bc4,
            b"BC4S" => Block::Bc4S,
            b"ATI2" | b"BC5U" => Block::Bc5,
            b"BC5S" => Block::Bc5S,
            b"BC6H" => Block::Bc6h,
            b"BC7L" | b"BC7\0" => Block::Bc7,
            b"ETC " | b"ETC1" => Block::Etc1,
            b"ETC2" => Block::Etc2,
            _ => {
                return Ok(match name {
                    36 => of(4, Sample::U16),
                    110 => of(4, Sample::S16),
                    111 => of(1, Sample::F16),
                    112 => of(2, Sample::F16),
                    113 => of(4, Sample::F16),
                    114 => of(1, Sample::F32),
                    115 => of(2, Sample::F32),
                    116 => of(4, Sample::F32),
                    _ => bail!(
                        Unsupported,
                        "a format called {:?} isn't read",
                        name.to_le_bytes().escape_ascii().to_string()
                    ),
                });
            }
        };
        if matches!(&name.to_le_bytes(), b"DXT2" | b"DXT4") {
            *alpha = Some(Alpha::Premultiplied);
        }
        return Ok(Stored::As(Format::Block(block)));
    }
    let bytes = match bits {
        8 | 16 | 24 | 32 => bits / 8,
        _ => bail!(Unsupported, "{bits}-bit pixels aren't read"),
    };
    // Alpha counts only when a flag says it's there.
    let has_alpha = flags & 0x3 != 0 && masks[3] != 0;
    let [r, g, bl, a] = masks;
    // Two bytes of a normal map, or of a bump map, whose values are signed.
    if flags & 0x8_0000 != 0 {
        return Ok(match (bits, r, g) {
            (16, 0xFF, 0xFF00) => of(2, Sample::S8),
            (32, 0xFF, 0xFF00) => of(4, Sample::S8),
            (32, 0xFFFF, 0xFFFF_0000) => of(2, Sample::S16),
            _ => bail!(Unsupported, "signed {bits}-bit pixels like these aren't read"),
        });
    }
    // Brightness, or alpha by itself.
    if flags & 0x2 != 0 && flags & 0x2_0040 == 0 && bits == 8 {
        return Ok(texture::A8);
    }
    if flags & 0x2_0000 != 0 || flags & 0x40 != 0 && (g, bl) == (0, 0) {
        return Ok(match (bits, r, has_alpha) {
            (8, 0 | 0xFF, false) => texture::R8,
            (16, 0 | 0xFFFF, false) => of(1, Sample::U16),
            (16, 0xFF, _) => texture::LA8,
            (8, 0x0F, true) => Stored::Bits(1, Channels::GrayAlpha, [0x0F, 0xF0, 0, 0], "LA4"),
            _ => bail!(Unsupported, "{bits}-bit gray pixels like these aren't read"),
        });
    }
    ensure!(flags & 0x40 != 0, Unsupported, "pixels of kind {flags:#x} aren't read");
    if bl == 0 && !has_alpha {
        match (bits, r, g) {
            (16, 0xFF, 0xFF00) => return Ok(texture::RG8),
            (32, 0xFFFF, 0xFFFF_0000) => return Ok(of(2, Sample::U16)),
            _ => {}
        }
    }
    for known in [
        texture::RGB565,
        texture::ARGB1555,
        texture::XRGB1555,
        texture::ARGB4,
        texture::RGB10A2,
        texture::BGR10A2,
    ] {
        if let Stored::Bits(n, _, m, _) = known
            && u32::from(n) == bytes
            && m == [r, g, bl, if has_alpha { a } else { 0 }]
        {
            // Many files say red and blue of 10 bits the wrong way round, but there's no telling which.
            return Ok(known);
        }
    }
    // Whole bytes in some order.
    let byte = |m: u32| (0..bytes as u8).find(|&i| m == 0xFF << (i * 8));
    if let (Some(r), Some(g), Some(bl)) = (byte(r), byte(g), byte(bl)) {
        return Ok(match (bytes, [r, g, bl], byte(a).filter(|_| has_alpha)) {
            (4, [0, 1, 2], Some(3)) => texture::RGBA8,
            (4, [2, 1, 0], Some(3)) => texture::BGRA8,
            (4, [0, 1, 2], None) => texture::RGBX8,
            (4, [2, 1, 0], None) => texture::BGRX8,
            (3, [0, 1, 2], _) => texture::RGB8,
            (3, [2, 1, 0], _) => texture::BGR8,
            (_, [r, g, bl], a) => {
                let c = if a.is_some() { Channels::Rgba } else { Channels::Rgb };
                Stored::Order(bytes as u8, c, [r, g, bl, a.unwrap_or(FULL)], "8-bit channels")
            }
        });
    }
    let room = if bits == 32 { u32::MAX } else { (1 << bits) - 1 };
    // Masks that are missing, or reach past the pixel, mean the usual layout.
    if r | g | bl == 0 || (r | g | bl) & !room != 0 {
        return Ok(match (bytes, has_alpha) {
            (4, true) => texture::BGRA8,
            (4, false) => texture::BGRX8,
            (3, _) => texture::BGR8,
            (2, _) => texture::RGB565,
            _ => texture::R8,
        });
    }
    let c = if has_alpha { Channels::Rgba } else { Channels::Rgb };
    Ok(Stored::Bits(
        bytes as u8,
        c,
        [r, g, bl, if has_alpha { a & room } else { 0 }],
        "packed channels",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, Part};

    /// A file from before DXGI. `pixel` is its flags, name, bits and masks.
    fn dds(w: u32, h: u32, levels: u32, pixel: [u32; 7], caps2: u32, data: &[u8]) -> Vec<u8> {
        let mut words = [0u32; 32];
        words[0] = u32::from_le_bytes(*b"DDS ");
        words[1] = 124;
        (words[3], words[4], words[7]) = (h, w, levels);
        words[19] = 32;
        words[20..27].copy_from_slice(&pixel);
        words[28] = caps2;
        let mut out: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        out.extend(data);
        out
    }

    fn read(b: &[u8]) -> Image {
        crate::read(b, "").unwrap()
    }

    #[test]
    fn plain_layouts() {
        let bgra = [0x41, 0, 32, 0xFF_0000, 0xFF00, 0xFF, 0xFF00_0000];
        let image = read(&dds(1, 1, 1, bgra, 0, &[1, 2, 3, 4]));
        assert_eq!((image.format(), image.data()), (Format::RGBA8, &[3, 2, 1, 4][..]));
        // The same without its alpha.
        let image = read(&dds(
            1,
            1,
            0,
            [0x40, 0, 32, 0xFF_0000, 0xFF00, 0xFF, 0],
            0,
            &[1, 2, 3, 4],
        ));
        assert_eq!((image.format(), image.data()), (Format::RGB8, &[3, 2, 1][..]));
        let image = read(&dds(
            1,
            1,
            1,
            [0x40, 0, 16, 0xF800, 0x7E0, 0x1F, 0],
            0,
            &0x07E0u16.to_le_bytes(),
        ));
        assert_eq!(image.data(), [0, 255, 0]);
        let image = read(&dds(2, 1, 1, [0x2_0000, 0, 8, 0xFF, 0, 0, 0], 0, &[7, 9]));
        assert_eq!((image.format(), image.data()), (Format::GRAY8, &[7, 9][..]));
        // Masks that say red is where it can't be.
        let image = read(&dds(
            1,
            1,
            1,
            [0x40, 0, 24, 0xFF00_0000, 0xFF00, 0xFF, 0],
            0,
            &[1, 2, 3],
        ));
        assert_eq!(image.data(), [3, 2, 1]);
    }

    #[test]
    fn mipmaps_and_cubes() {
        let dxt1 = [4, u32::from_le_bytes(*b"DXT1"), 0, 0, 0, 0, 0];
        // Six faces of 8 by 8 with every level: 4, 1, 1 and 1 blocks.
        let blocks: Vec<u8> = (0..6 * 7).flat_map(|i| [i; 8]).collect();
        let image = read(&dds(8, 8, 4, dxt1, CUBE | 0xFC00, &blocks));
        let info = image.info();
        assert!(info.is_cube() && info.shape.levels == 4 && image.is_whole());
        assert_eq!(info.format, Format::Block(Block::Bc1));
        let part = Part {
            face: 2,
            level: 1,
            ..Part::default()
        };
        assert_eq!(image.view(part).unwrap().data, [2 * 7 + 4; 8]);
        // One level too many, and the last ones missing.
        let image = read(&dds(8, 8, 9, dxt1, 0, &blocks[..40]));
        assert!(!image.is_whole() && image.shape().levels == 4);
        assert_eq!(
            image
                .view(Part {
                    level: 3,
                    ..Part::default()
                })
                .unwrap()
                .data,
            [0; 8]
        );
        assert!(crate::read(&dds(64, 64, 1, dxt1, 0, &blocks[..40]), "").is_err());
    }

    #[test]
    fn dx10_headers() {
        let dx10 = |dxgi: u32, dimension: u32, misc: u32, array: u32, misc2: u32, data: &[u8]| {
            let head: Vec<u8> = [dxgi, dimension, misc, array, misc2]
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect();
            let mut file = dds(
                4,
                4,
                1,
                [4, u32::from_le_bytes(*b"DX10"), 0, 0, 0, 0, 0],
                0,
                &[&head, data].concat(),
            );
            file[24] = 3;
            file
        };
        let image = read(&dx10(99, 3, 0, 2, 2, &[5; 32]));
        let info = image.info();
        assert_eq!((info.format, info.shape.layers), (Format::Block(Block::Bc7), 2));
        assert_eq!(
            (info.alpha, &info.color),
            (Alpha::Premultiplied, &Color::srgb().declared())
        );
        let image = read(&dx10(80, 4, 0, 1, 0, &[5; 24]));
        assert!(image.info().is_volume() && image.shape().depth == 3);
        assert!(crate::read(&dx10(1000, 3, 0, 1, 0, &[0; 64]), "").is_err());
    }
}
