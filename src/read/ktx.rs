//! KTX, version 1: OpenGL's textures, named by its numbers.

use std::borrow::Cow;

use super::orientation;
use super::texture::{self, Stored, gather, of, of_gl, tags};
use crate::bytes::{be32, le32, size, some, swap_by};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Plan};
use crate::{Alpha, Channels, Color, Format, Info, Part, Sample, Shape};

const MAGIC: [u8; 12] = *b"\xABKTX 11\xBB\r\n\x1A\n";

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(&MAGIC), Corrupt, "it doesn't start as a KTX does");
    let big = match le32(b, 12)? {
        0x0403_0201 => false,
        0x0102_0304 => true,
        _ => bail!(Corrupt, "no telling which way round its numbers are"),
    };
    let word = |at: usize| if big { be32(b, at) } else { le32(b, at) };
    let (kind, kind_bytes, layout, internal) = (word(16)?, word(20)?, word(24)?, word(28)?);
    let (stored, srgb) = if kind == 0 {
        let Some((block, srgb)) = of_gl(internal) else {
            bail!(Unsupported, "OpenGL format {internal:#06X} isn't read");
        };
        (Stored::As(Format::Block(block)), srgb)
    } else {
        (plain(kind, layout)?, matches!(internal, 0x8C40..=0x8C43))
    };
    let shape = Shape {
        width: word(36)?,
        height: word(40)?.max(1),
        depth: word(44)?.max(1),
        layers: word(48)?.max(1),
        faces: if word(52)? == 6 { 6 } else { 1 },
        ..Shape::flat(1, 1)
    };
    let shape = Shape {
        levels: super::levels(&shape, word(56)?),
        ..shape
    };

    let format = stored.format();
    let mut info = Info::new(format, shape).stored(stored.name());
    // These are BC1 and PVRTC without their alpha.
    if matches!(internal, 0x83F0 | 0x8C4C | 0x8C00 | 0x8C01 | 0x8A54 | 0x8A55) && kind == 0 {
        info.alpha = Alpha::Opaque;
    }
    if srgb {
        info.color = Color::srgb().declared();
    }
    let keys = size(word(60)?);
    info.tags = tags(some(b, 64, keys), big);
    if let Some((_, o)) = info.tags.iter().find(|t| t.0 == "KTXorientation") {
        let (left, up) = (o.contains("S=l"), o.contains("T=u"));
        info.orientation = orientation(left, up);
    }

    let start = keys.saturating_add(64);
    Ok(Plan::new(info, move |want| {
        // Rows of plain pixels are padded to four bytes, and each level starts with its size.
        let row = |w: u32| match stored {
            Stored::As(f @ Format::Block(_)) => f.row_bytes(w),
            _ => (w as usize).saturating_mul(stored.unit_bytes()).next_multiple_of(4),
        };
        let slice = |(w, h, _): (u32, u32, u32)| row(w).saturating_mul(format.rows(h) as usize);
        let mut starts = Vec::new();
        let mut at = start;
        for level in 0..want.levels {
            starts.push(at.saturating_add(4));
            let (w, h, d) = shape.level_size(level);
            let n = [d, shape.layers, shape.faces]
                .iter()
                .fold(slice((w, h, d)), |n, &by| n.saturating_mul(by as usize));
            at = at.saturating_add(4).saturating_add(n);
        }
        // Numbers of a big-endian file are turned to little-endian ones, as other files have.
        let swap = big && kind_bytes > 1;
        gather(stored, want, b.len().saturating_sub(start), |p: Part| {
            let (w, h, d) = shape.level_size(p.level);
            let one = slice((w, h, d)).saturating_mul(d as usize);
            let index = (p.layer as usize).saturating_mul(shape.faces as usize) + p.face as usize;
            let piece = some(
                b,
                starts[p.level as usize].saturating_add(one.saturating_mul(index)),
                one,
            );
            let tight = size(stored.bytes((w, 1, 1)));
            if format.is_block() || row(w) == tight && !swap {
                return Cow::Borrowed(piece);
            }
            let mut out: Vec<u8> = piece
                .chunks(row(w))
                .flat_map(|r| &r[..r.len().min(tight)])
                .copied()
                .collect();
            if swap {
                swap_by(&mut out, size(kind_bytes));
            }
            Cow::Owned(out)
        })
    }))
}

/// OpenGL's number for what a channel is, and for which there are.
fn plain(kind: u32, layout: u32) -> Result<Stored> {
    const RED: u32 = 0x1903;
    const ALPHA: u32 = 0x1906;
    const RGB: u32 = 0x1907;
    const RGBA: u32 = 0x1908;
    const LUMINANCE: u32 = 0x1909;
    const LUMINANCE_ALPHA: u32 = 0x190A;
    const RG: u32 = 0x8227;
    const BGR: u32 = 0x80E0;
    const BGRA: u32 = 0x80E1;
    let sample = match kind {
        0x1400 => Sample::S8,
        0x1401 | 0x8367 => Sample::U8,
        0x1402 => Sample::S16,
        0x1403 => Sample::U16,
        0x140B | 0x8D61 => Sample::F16,
        0x1406 => Sample::F32,
        _ => {
            return Ok(match (kind, layout) {
                (0x8033, RGBA) => texture::RGBA4,
                (0x8033, BGRA) => texture::BGRA4,
                (0x8365, BGRA) => texture::ARGB4,
                (0x8034, RGBA) => texture::RGBA5551,
                (0x8034, BGRA) => texture::BGRA5551,
                (0x8366, BGRA) => texture::ARGB1555,
                (0x8363, RGB) => texture::RGB565,
                (0x8363, BGR) => texture::BGR565,
                (0x8035, RGBA) => texture::ABGR8,
                (0x8368, RGBA) => texture::RGB10A2,
                (0x8368, BGRA) => texture::BGR10A2,
                (0x8C3B, RGB) => Stored::Rg11B10F,
                (0x8C3E, RGB) => Stored::Rgb9E5,
                _ => bail!(Unsupported, "OpenGL type {kind:#06X} of {layout:#06X} isn't read"),
            });
        }
    };
    Ok(match (layout, sample) {
        // The ones for whole numbers, which are read as fractions.
        (RED | LUMINANCE | 0x8D94, _) => of(1, sample),
        (RG | 0x8228, _) => of(2, sample),
        (RGB | 0x8D98 | 0x8C40, _) => of(3, sample),
        (RGBA | 0x8D99 | 0x8C42, _) => of(4, sample),
        (LUMINANCE_ALPHA, _) => Stored::As(Format::Plain(Channels::GrayAlpha, sample)),
        (ALPHA, Sample::U8) => texture::A8,
        (BGR, Sample::U8) => texture::BGR8,
        (BGRA, Sample::U8) => texture::BGRA8,
        _ => bail!(Unsupported, "OpenGL pixels of {layout:#06X} aren't read"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Block;

    fn ktx(words: [u32; 11], keys: &[u8], data: &[u8], big: bool) -> Vec<u8> {
        let put = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut out = MAGIC.to_vec();
        out.extend(put(0x0403_0201));
        out.extend(words.into_iter().flat_map(put));
        out.extend(put(keys.len() as u32));
        out.extend(keys);
        out.extend(data);
        out
    }

    #[test]
    fn rows_are_unpadded_and_levels_found() {
        // RGB, 3 by 2 then 1 by 1. Rows of 9 bytes take 12.
        let mut data = 24u32.to_le_bytes().to_vec();
        data.extend([1, 1, 1, 2, 2, 2, 3, 3, 3, 0, 0, 0, 4, 4, 4, 5, 5, 5, 6, 6, 6, 0, 0, 0]);
        data.extend(4u32.to_le_bytes());
        data.extend([7, 7, 7, 0]);
        let keys = b"\x17\0\0\0KTXorientation\0S=r,T=u\0\0";
        let file = ktx(
            [0x1401, 1, 0x1907, 0x1907, 0x1907, 3, 2, 0, 0, 1, 2],
            keys,
            &data,
            false,
        );
        let image = crate::read(&file, "").unwrap();
        // Turned the right way up.
        assert_eq!(image.info().orientation, 4);
        assert_eq!(
            image.data(),
            [4, 4, 4, 5, 5, 5, 6, 6, 6, 1, 1, 1, 2, 2, 2, 3, 3, 3, 7, 7, 7]
        );
    }

    #[test]
    fn big_endian_files() {
        let mut data = 8u32.to_be_bytes().to_vec();
        data.extend([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0, 0]);
        let file = ktx([0x1403, 2, 0x1907, 0x8054, 0x1907, 1, 1, 0, 0, 1, 1], &[], &data, true);
        let image = crate::read(&file, "").unwrap();
        let want: Vec<u8> = [0x1234u16, 0x5678, 0x9ABC]
            .iter()
            .flat_map(|v| v.to_ne_bytes())
            .collect();
        assert_eq!(image.data(), want);
    }

    #[test]
    fn blocks() {
        let mut data = 16u32.to_le_bytes().to_vec();
        data.extend([3; 16]);
        let file = ktx([0, 1, 0, 0x93D4, 0x1908, 6, 6, 0, 0, 1, 1], &[], &data, false);
        let image = crate::read(&file, "").unwrap();
        assert_eq!(image.format(), Format::Block(Block::Astc(6, 6)));
        assert!(image.info().color.declared);
    }
}
