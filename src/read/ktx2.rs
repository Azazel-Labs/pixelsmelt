//! KTX2: every format with a place here, compressed with Zstandard, zlib or nothing, and with mipple's rearranging
//! undone.

use std::borrow::Cow;
use std::num::NonZeroU32;
use std::time::Duration;

use super::orientation;
use super::texture::{Stored, gather, of_vk, tags};
use crate::bytes::{FREE, can_make, get, le32, le64, size, some, u8_at};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Alpha, Animation, Color, Error, ErrorKind, Format, Info, Primaries, Shape, Transfer, split};

pub(crate) const MAGIC: [u8; 12] = *b"\xABKTX 20\xBB\r\n\x1A\n";
pub(crate) const HEADER: usize = 80;
/// Our own name for how long each frame is, in microseconds with spaces between: KTX2 has one length for all.
pub(crate) const DELAYS: &str = "pixelsmelt.delays";

/// The ways levels can be compressed: `supercompressionScheme`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scheme {
    None,
    Zstd,
    Zlib,
}

/// A mipmap level: where it is, its size there, and its size once inflated.
#[derive(Clone, Copy)]
struct Level {
    at: usize,
    len: usize,
    split: bool,
}

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(&MAGIC), Corrupt, "it doesn't start as a KTX2 does");
    get(b, 0, HEADER)?;
    let word = |at: usize| le32(b, at);
    let dfd = some(b, size(word(48)?), size(word(52)?));
    let vk = word(12)?;
    let scheme = match word(44)? {
        0 => Scheme::None,
        1 => bail!(Unsupported, "Basis Universal textures (ETC1S) aren't read yet"),
        2 => Scheme::Zstd,
        3 => Scheme::Zlib,
        n => bail!(Unsupported, "supercompression scheme {n} isn't read"),
    };
    if vk == 0 && dfd.get(12) == Some(&166) {
        bail!(Unsupported, "Basis Universal textures (UASTC) aren't read yet");
    }
    let Some((stored, srgb)) = of_vk(vk) else {
        bail!(Unsupported, "Vulkan format {vk} isn't read");
    };
    let mut shape = Shape {
        width: word(20)?,
        height: word(24)?.max(1),
        depth: word(28)?.max(1),
        layers: word(32)?.max(1),
        faces: if word(36)? == 6 { 6 } else { 1 },
        ..Shape::flat(1, 1)
    };
    // No levels means one, and that whoever loads it should make the rest.
    let count = word(40)?.max(1);
    ensure!(
        count <= shape.full_levels(),
        Corrupt,
        "{count} mipmap levels are too many for its size"
    );
    shape.levels = count;

    let format = stored.format();
    let (kv_at, kv_len) = (size(word(56)?), size(word(60)?));
    let raw_keys = some(b, kv_at, kv_len);
    let mut info = Info::new(format, shape);
    info.tags = tags(raw_keys, false);
    let tag = |key: &str| info.tags.iter().find(|t| t.0 == key).map(|t| t.1.clone());

    let marks = tag(split::KEY).unwrap_or_default().into_bytes();
    let mut levels = Vec::new();
    for i in 0..count as usize {
        let at = HEADER + 24 * i;
        levels.push(Level {
            at: size(le64(b, at)?),
            len: size(le64(b, at + 8)?),
            split: marks.get(i) == Some(&b'1'),
        });
    }
    let split = levels.iter().any(|l| l.split);
    info.stored = {
        let how = match scheme {
            Scheme::None => "",
            Scheme::Zstd => ", Zstandard",
            Scheme::Zlib => ", zlib",
        };
        format!("{}{how}{}", stored.name(), if split { ", fields split" } else { "" }).into()
    };
    if split {
        ensure!(format.is_block(), Corrupt, "only blocks can have their fields split");
    }

    info.color = color(dfd, srgb);
    // BC1 has two numbers, one for a file that has no use for its alpha.
    if matches!(vk, 131 | 132) {
        info.alpha = Alpha::Opaque;
    } else if format.has_alpha() && dfd.get(15).is_some_and(|f| f & 1 != 0) {
        info.alpha = Alpha::Premultiplied;
    }
    if let Some(o) = tag("KTXorientation") {
        info.orientation = orientation(o.starts_with('l'), o.as_bytes().get(1) == Some(&b'u'));
    }
    if let Some(s) = tag("KTXswizzle")
        && let Ok(s) = <[u8; 4]>::try_from(s.as_bytes())
        && s != *b"rgba"
        && s.iter().all(|c| b"rgba01".contains(c))
    {
        info.swizzle = Some(s);
    }
    // Two channels that are to be used as gray and alpha are just that.
    let mut stored = stored;
    if info.swizzle == Some(*b"rrrg")
        && let Stored::As(Format::Plain(crate::Channels::Rg, s)) = stored
    {
        let format = Format::Plain(crate::Channels::GrayAlpha, s);
        stored = Stored::As(format);
        (info.format, info.swizzle) = (format, None);
        info.alpha = if dfd.get(15).is_some_and(|f| f & 1 != 0) {
            Alpha::Premultiplied
        } else {
            Alpha::Straight
        };
    }
    if let Some(a) = timing(raw_keys, shape.layers) {
        shape.frames = std::mem::replace(&mut shape.layers, 1);
        info.shape = shape;
        info.animation = Some(a);
    }
    Ok(Plan::new(info, move |want| {
        pixels(b, stored, scheme, &shape, &levels, want)
    }))
}

fn pixels(b: &[u8], stored: Stored, scheme: Scheme, file: &Shape, levels: &[Level], want: &Shape) -> Result<Pixels> {
    let pictures = size(file.pictures());
    let one = |l: u32| size(stored.bytes(file.level_size(l)));
    if scheme == Scheme::None && !levels.iter().any(|l| l.split) {
        return gather(stored, want, b.len(), |p| {
            let index = index(file, p);
            let (level, one) = (levels[p.level as usize], one(p.level));
            let at = one.saturating_mul(index);
            Cow::Borrowed(some(
                b,
                level.at.saturating_add(at),
                one.min(level.len.saturating_sub(at)),
            ))
        });
    }
    let mut open = Open::default();
    let mut whole = true;
    // The usual texture has one picture, whose levels are inflated right where they belong.
    if let Stored::As(format) = stored
        && pictures == 1
        && (format.is_block() || cfg!(target_endian = "little"))
    {
        let need = size(want.bytes(format));
        can_make(need, b.len(), MOST)?;
        let mut data = vec![0; need];
        let mut left = &mut data[..];
        for l in 0..want.levels {
            let (out, rest) = left.split_at_mut(one(l));
            whole &= level(b, format, scheme, levels[l as usize], &mut open, out, l)?;
            left = rest;
        }
        return Ok(Pixels { data, whole });
    }
    let mut all = Vec::new();
    for l in 0..want.levels {
        let need = one(l).saturating_mul(pictures);
        can_make(need, b.len(), MOST)?;
        let mut out = vec![0; need];
        whole &= level(b, stored.format(), scheme, levels[l as usize], &mut open, &mut out, l)?;
        all.push(out);
    }
    let have = all.iter().map(Vec::len).sum();
    let mut pixels = gather(stored, want, have, |p| {
        let one = one(p.level);
        Cow::Borrowed(some(&all[p.level as usize], one * index(file, p), one))
    })?;
    pixels.whole &= whole;
    Ok(pixels)
}

/// Zstandard makes at most a 128 KiB block of 4 bytes, and zlib far less.
const MOST: usize = 1 << 15;

/// Which picture of a level a part is.
fn index(file: &Shape, p: crate::Part) -> usize {
    // Frames are the file's layers.
    let layer = (p.frame as usize).saturating_mul(file.layers as usize) + p.layer as usize;
    layer.saturating_mul(file.faces as usize) + p.face as usize
}

/// What's kept from one level to the next so that it's made only once.
#[derive(Default)]
struct Open {
    zstd: Option<ruzstd::decoding::FrameDecoder>,
    buffer: Vec<u8>,
}

/// Reads a level into `out`. Whether it was all there: a level but the first that's missing or damaged is left as zero.
fn level(b: &[u8], format: Format, scheme: Scheme, l: Level, open: &mut Open, out: &mut [u8], n: u32) -> Result<bool> {
    let result = try_level(b, format, scheme, l, open, out);
    match result {
        Ok(()) => Ok(true),
        Err(e) if n == 0 => Err(e),
        Err(_) => {
            out.fill(0);
            Ok(false)
        }
    }
}

fn try_level(b: &[u8], format: Format, scheme: Scheme, l: Level, open: &mut Open, out: &mut [u8]) -> Result<()> {
    let src = get(b, l.at, l.len)?;
    if !l.split {
        let n = inflate(scheme, src, open, out)?;
        ensure!(
            n == out.len(),
            Corrupt,
            "a level of {n} bytes where {} were due",
            out.len()
        );
        return Ok(());
    }
    let Format::Block(block) = format else {
        bail!(Corrupt, "only blocks can have their fields split");
    };
    if scheme == Scheme::None {
        return split::join(block, src, out);
    }
    let mut buffer = std::mem::take(&mut open.buffer);
    let most = split::max_len(out.len());
    if buffer.len() < most {
        buffer.resize(most, 0);
    }
    let result = inflate(scheme, src, open, &mut buffer[..most]).and_then(|n| split::join(block, &buffer[..n], out));
    open.buffer = buffer;
    result
}

/// Inflates `src` to the start of `out`. How many bytes there were; more than there's room for is an error.
fn inflate(scheme: Scheme, src: &[u8], open: &mut Open, out: &mut [u8]) -> Result<usize> {
    match scheme {
        Scheme::None => {
            let n = src.len().min(out.len());
            out[..n].copy_from_slice(&src[..n]);
            Ok(src.len())
        }
        Scheme::Zstd => {
            let decoder = open.zstd.get_or_insert_default();
            // A window need never be larger than what's made.
            decoder.set_max_window_size((out.len().max(FREE) as u64).next_power_of_two().max(1 << 23));
            decoder
                .decode_all(src, out)
                .map_err(|_| Error::new(ErrorKind::Corrupt, "damaged Zstandard data"))
        }
        Scheme::Zlib => {
            let mut zlib = fdeflate::Decompressor::new();
            let (mut read, mut made) = (0, 0);
            while !zlib.is_done() {
                let (r, m) = zlib
                    .read(&src[read..], out, made, true)
                    .map_err(|_| Error::new(ErrorKind::Corrupt, "damaged zlib data"))?;
                (read, made) = (read + r, made + m);
                ensure!(
                    r + m > 0 || zlib.is_done(),
                    Corrupt,
                    "a level that's not the size it should be"
                );
            }
            Ok(made)
        }
    }
}

/// What the data format descriptor says of the colors.
fn color(dfd: &[u8], srgb: bool) -> Color {
    let mut color = if srgb { Color::srgb() } else { Color::linear() };
    let at = |i| u8_at(dfd, i).unwrap_or(0);
    color.primaries = match at(13) {
        0 | 1 => Primaries::Bt709,
        4 => Primaries::Bt2020,
        10 => Primaries::DisplayP3,
        11 => Primaries::AdobeRgb,
        _ => Primaries::Other,
    };
    let said = match at(14) {
        1 => Some(Transfer::Linear),
        2 => Some(Transfer::Srgb),
        8 | 9 => Some(Transfer::Hlg),
        10 | 11 => Some(Transfer::Pq),
        _ => None,
    };
    if let Some(t) = said {
        color.transfer = t;
    }
    color.declared = srgb || said.is_some();
    color
}

/// Layers that are frames: `KTXanimData` has a frame's length, how many of those are a second, and how many times it
/// plays, 0 for ever.
fn timing(keys: &[u8], layers: u32) -> Option<Animation> {
    if layers < 2 {
        return None;
    }
    let name = b"KTXanimData\0";
    let at = keys.windows(name.len()).position(|w| w == name)? + name.len();
    let word = |i: usize| le32(keys, at + i * 4).ok();
    let (length, per, plays) = (word(0)?, word(1)?, word(2)?);
    let nanos = u64::from(length) * 1_000_000_000 / u64::from(per.max(1));
    // Checked, as a few bytes can say there are billions of layers.
    if layers >= 1 << 20 {
        return None;
    }
    // Lengths of their own, when all of them are there.
    let each = tags(keys, false)
        .into_iter()
        .find(|t| t.0 == DELAYS)
        .and_then(|(_, each)| {
            let each: Option<Vec<_>> = each
                .split(' ')
                .map(|d| d.parse().ok().map(Duration::from_micros))
                .collect();
            each.filter(|e| e.len() == layers as usize)
        });
    Some(Animation {
        delays: each.unwrap_or_else(|| vec![Duration::from_nanos(nanos); layers as usize]),
        plays: NonZeroU32::new(plays),
        declared: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    #[test]
    fn zlib_levels_must_be_whole_and_the_right_size() {
        // Flat enough to be a long run, and with a stretch that isn't one.
        let pixels: Vec<u8> = (0..64 * 64 * 4)
            .map(|i| if i < 9000 { 7 } else { (i * i / 128) as u8 })
            .collect();
        let image = Image::flat(Format::RGBA8, 64, 64, pixels.clone()).unwrap();
        let plain = image.to_ktx2().unwrap();
        let start = size(le64(&plain, HEADER).unwrap());
        let file = |level: &[u8]| {
            let mut file = plain[..start].to_vec();
            file[44..48].copy_from_slice(&3u32.to_le_bytes());
            file[HEADER + 8..HEADER + 16].copy_from_slice(&(level.len() as u64).to_le_bytes());
            file.extend_from_slice(level);
            crate::read(&file, "")
        };
        let level = fdeflate::compress_to_vec(&pixels);
        assert_eq!(file(&level).unwrap().data(), pixels);
        for wrong in [
            &fdeflate::compress_to_vec(&pixels[4..])[..],
            &fdeflate::compress_to_vec(&[&pixels[..], &[7; 4]].concat()),
            &level[..level.len() / 2],
            &level[..level.len() - 1],
            &[],
        ] {
            assert!(file(wrong).is_err());
        }
        let mut damaged = level;
        damaged[2] ^= 0xFF;
        assert!(file(&damaged).is_err());
    }
}
