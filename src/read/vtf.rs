//! VTF, the Source engine's textures: animations, cube maps, volumes and mipmaps, smallest level first.

use std::borrow::Cow;
use std::time::Duration;

use super::texture::{self, Stored, gather, of};
use crate::bytes::{get, le16, le32, size, some, u8_at};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Plan};
use crate::{Alpha, Animation, Block, Channels, Color, Format, Info, Part, Sample, Shape};

const SRGB: u32 = 0x40;
const CUBE: u32 = 0x4000;

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(b"VTF\0"), Corrupt, "it doesn't start as a VTF does");
    let (major, minor) = (le32(b, 4)?, le32(b, 8)?);
    ensure!(major == 7, Unsupported, "version {major}.{minor} isn't read");
    let flags = le32(b, 20)?;
    let mut shape = Shape {
        frames: u32::from(le16(b, 24)?).max(1),
        depth: if minor >= 2 { u32::from(le16(b, 63)?).max(1) } else { 1 },
        ..Shape::flat(le16(b, 16)?.into(), le16(b, 18)?.into())
    };
    shape.levels = super::levels(&shape, u8_at(b, 56)?.into());
    if flags & CUBE != 0 {
        shape.faces = 6;
    }
    let stored = pixels(le32(b, 52)?)?;
    let start = if minor >= 3 {
        // A list says where everything is.
        let count = le32(b, 68)?.min(32) as usize;
        let mut found = None;
        for i in 0..count {
            let entry = get(b, 80 + i * 8, 8)?;
            if entry[..3] == [0x30, 0, 0] {
                found = Some(size(le32(entry, 4)?));
            }
        }
        let Some(at) = found else {
            bail!(Empty, "it has no pixels")
        };
        at
    } else {
        // After a thumbnail.
        let low = le32(b, 57)?;
        let thumb = (u32::from(u8_at(b, 61)?), u32::from(u8_at(b, 62)?), 1);
        let low = if low == u32::MAX {
            0
        } else {
            size(pixels(low)?.bytes(thumb))
        };
        size(le32(b, 12)?).saturating_add(low)
    };

    let format = stored.format();
    let mut info = Info::new(format, shape).stored(stored.name());
    if flags & SRGB != 0 && !format.is_hdr() {
        info.color = Color::srgb().declared();
    }
    // This number says that holes in it aren't meant.
    if format == Format::Block(Block::Bc1) && le32(b, 52)? == 13 {
        info.alpha = Alpha::Opaque;
    }
    if shape.frames > 1 {
        // How fast is up to the material that uses it. This is what most say.
        info.animation = Some(Animation::even(shape.frames, Duration::from_nanos(1_000_000_000 / 15)));
    }
    // Before 7.5 a cube map can have a seventh picture, of a ball. Programs differ on how a header says so, but there's
    // only room for one if there is one.
    let mut stored_faces = shape.faces as usize;
    if shape.faces == 6 && minor < 5 {
        let face = (0..shape.levels).fold(0u64, |n, l| n.saturating_add(stored.bytes(shape.level_size(l))));
        let room = b.len().saturating_sub(start) as u64;
        stored_faces += usize::from(room >= face.saturating_mul(7 * u64::from(shape.frames)));
    }
    Ok(Plan::new(info, move |want| {
        let one = |l| size(stored.bytes(shape.level_size(l)));
        let pictures = shape.frames as usize * stored_faces;
        gather(stored, want, b.len().saturating_sub(start), |p: Part| {
            let smaller = (p.level + 1..shape.levels)
                .fold(start, |n: usize, l| n.saturating_add(one(l).saturating_mul(pictures)));
            let index = p.frame as usize * stored_faces + p.face as usize;
            let one = one(p.level);
            Cow::Borrowed(some(b, smaller.saturating_add(one.saturating_mul(index)), one))
        })
    }))
}

fn pixels(number: u32) -> Result<Stored> {
    Ok(match number {
        0 => texture::RGBA8,
        1 => texture::ABGR8,
        2 | 9 => texture::RGB8,
        3 | 10 => texture::BGR8,
        // Named from the lowest bits, unlike everyone else's.
        4 => texture::BGR565,
        5 => texture::R8,
        6 => texture::LA8,
        8 => texture::A8,
        11 => texture::ARGB8,
        12 => texture::BGRA8,
        13 | 20 => Stored::As(Format::Block(Block::Bc1)),
        14 => Stored::As(Format::Block(Block::Bc2)),
        15 => Stored::As(Format::Block(Block::Bc3)),
        16 => texture::BGRX8,
        17 => texture::RGB565,
        18 => texture::XRGB1555,
        19 => texture::ARGB4,
        21 => texture::ARGB1555,
        22 => of(2, Sample::S8),
        23 | 26 => of(4, Sample::S8),
        24 => of(4, Sample::F16),
        25 => of(4, Sample::U16),
        27 => of(1, Sample::F32),
        28 => of(3, Sample::F32),
        29 => Stored::As(Format::Plain(Channels::Rgba, Sample::F32)),
        _ => bail!(Unsupported, "Valve format {number} isn't read"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A version 7.2 file with a 1 by 1 BC1 thumbnail, over `data` in the file's own order.
    fn vtf(format: u32, (w, h): (u16, u16), flags: u32, frames: u16, levels: u8, data: &[u8]) -> Vec<u8> {
        let mut b = b"VTF\0".to_vec();
        b.extend([7u32, 2, 80].iter().flat_map(|v| v.to_le_bytes()));
        b.extend([w, h].iter().flat_map(|v| v.to_le_bytes()));
        b.extend(flags.to_le_bytes());
        b.extend(frames.to_le_bytes());
        b.resize(52, 0);
        b.extend(format.to_le_bytes());
        b.push(levels);
        b.extend(13u32.to_le_bytes());
        b.extend([1, 1, 1, 0]);
        b.resize(80, 0);
        b.extend([0xAA; 8]);
        b.extend(data);
        b
    }

    #[test]
    fn levels_come_smallest_first() {
        // 2 by 2 in two frames, after both frames of 1 by 1.
        let mut data = vec![1, 2];
        data.extend([10, 11, 12, 13, 20, 21, 22, 23]);
        let image = crate::read(&vtf(5, (2, 2), 0, 2, 2, &data), "").unwrap();
        assert_eq!(image.data(), [10, 11, 12, 13, 1, 20, 21, 22, 23, 2]);
        assert!(!image.info().animation.as_ref().unwrap().declared);
    }

    #[test]
    fn a_ball_after_the_cube_is_left_out() {
        let faces: Vec<u8> = (0..14).collect();
        let image = crate::read(&vtf(5, (1, 1), CUBE, 2, 1, &faces), "").unwrap();
        assert_eq!(image.data(), [0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12]);
        let image = crate::read(&vtf(4, (1, 1), 0, 1, 1, &0x001Fu16.to_le_bytes()), "").unwrap();
        assert_eq!(image.data(), [255, 0, 0]);
        assert!(crate::read(&vtf(99, (1, 1), 0, 1, 1, &[0]), "").is_err());
    }
}
