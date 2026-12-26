//! Writing KTX2, the one kind of file that holds nearly everything an image here can be.

use crate::bytes::le_to_native;
use crate::error::{Result, bail, ensure};
use crate::read::ktx2::{DELAYS, HEADER, MAGIC};
use crate::read::texture::to_vk;
use crate::{Alpha, Block, Channels, Format, Image, Primaries, Sample, Transfer, split};

/// A compressor: bytes to a Zstandard frame of them.
pub type Compress<'a> = &'a dyn Fn(&[u8]) -> Vec<u8>;

/// How [`Image::to_ktx2_with`] writes a file. The default is levels as they are, which any reader can use.
#[derive(Clone, Copy, Default)]
pub struct Ktx2Options<'a> {
    /// Compresses a level with Zstandard. This crate only reads it, so bring a compressor: with the `zstd` crate,
    /// `Some(&|level| zstd::bulk::compress(level, 19).unwrap())`.
    pub zstd: Option<Compress<'a>>,
    /// Whether the fields of blocks are [split up](crate::split) before they're compressed.
    pub split: Split,
    /// What wrote the file, for its `KTXwriter`. By default that's this crate.
    pub writer: Option<&'a str>,
}

/// Whether to [split up](crate::split) blocks' fields before compressing them. That makes most textures smaller, but only
/// this crate and mipple can read the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Split {
    /// Never.
    #[default]
    Off,
    /// For each level that it makes smaller.
    Auto,
    /// Always.
    On,
}

impl std::fmt::Debug for Ktx2Options<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ktx2Options")
            .field("zstd", &self.zstd.is_some())
            .field("split", &self.split)
            .field("writer", &self.writer)
            .finish()
    }
}

/// Names this writes by itself, or that were only true of the file an image came from.
const OWN: [&str; 7] = [
    "KTXanimData",
    "KTXorientation",
    "KTXswizzle",
    "KTXwriter",
    "KTXwriterScParams",
    split::KEY,
    DELAYS,
];

impl Image {
    /// The image as a KTX2 file: every frame, layer, face, level and slice, in the format it's in. Frames become layers,
    /// with their timing beside them.
    ///
    /// What it can't hold is a color profile, and which page of a file it was.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](crate::ErrorKind::Unsupported) for an image with both frames and layers, or of blocks that need a
    /// quarter turn. [`decompress`](Self::decompress) turns them.
    pub fn to_ktx2(&self) -> Result<Vec<u8>> {
        self.to_ktx2_with(&Ktx2Options::default())
    }

    /// [`to_ktx2`](Self::to_ktx2), compressed.
    ///
    /// # Errors
    ///
    /// As [`to_ktx2`](Self::to_ktx2)'s, and [`Invalid`](crate::ErrorKind::Invalid) for fields to be split of an image
    /// that isn't blocks, or with no compressor to do it for.
    pub fn to_ktx2_with(&self, options: &Ktx2Options<'_>) -> Result<Vec<u8>> {
        let (info, s) = (self.info(), self.shape());
        ensure!(
            s.frames == 1 || s.layers == 1,
            Unsupported,
            "KTX2 has no way to hold both frames and layers"
        );
        let block = match info.format {
            Format::Block(b) => Some(b),
            Format::Plain(..) => None,
        };
        ensure!(
            options.split != Split::On || block.is_some() && options.zstd.is_some(),
            Invalid,
            "only blocks that are to be compressed can have their fields split"
        );
        let srgb = info.color.transfer == Transfer::Srgb;
        let Some(vk) = to_vk(info.format, srgb, info.has_alpha()) else {
            bail!(Unsupported, "KTX2 has no {}", info.format);
        };

        // Levels, each with every picture's.
        let mut split_up = Vec::new();
        let mut levels = Vec::new();
        for level in 0..s.levels {
            let mut data = Vec::new();
            for v in self.views().filter(|v| v.part.level == level) {
                data.extend_from_slice(v.data);
            }
            if let Format::Plain(_, sample) = info.format {
                le_to_native(&mut data, sample.bytes());
            }
            let raw = data.len();
            let mut done = false;
            if let Some(zstd) = options.zstd {
                let fields = match block {
                    Some(b) if options.split != Split::Off => Some(zstd(&split::split(b, &data)?)),
                    _ => None,
                };
                data = match fields {
                    Some(f) if options.split == Split::On => {
                        done = true;
                        f
                    }
                    Some(f) => {
                        let plain = zstd(&data);
                        done = f.len() < plain.len();
                        if done { f } else { plain }
                    }
                    None => zstd(&data),
                };
            }
            split_up.push(done);
            levels.push((data, raw));
        }

        let small = options.zstd.is_some();
        let dfd = describe(self, vk, small);
        let keys = self.keys(options, &split_up)?;
        let n = levels.len();
        let dfd_at = HEADER + 24 * n;
        let keys_at = dfd_at + dfd.len();
        let mut at = keys_at + keys.len();
        // The smallest level is first, each where a GPU can take it from.
        let align = if small { 1 } else { lcm4(info.format.unit_bytes()) };
        let mut places = vec![0; n];
        for (place, (data, _)) in places.iter_mut().zip(&levels).rev() {
            at = at.next_multiple_of(align);
            *place = at;
            at += data.len();
        }

        let mut out = Vec::with_capacity(at);
        out.extend_from_slice(&MAGIC);
        let sample = match info.format {
            Format::Plain(_, s) => s.bytes() as u32,
            Format::Block(_) => 1,
        };
        let one_is_none = |n: u32| if n > 1 { n } else { 0 };
        for v in [
            vk,
            sample,
            s.width,
            s.height,
            one_is_none(s.depth),
            one_is_none(s.layers.max(s.frames)),
            s.faces,
            s.levels,
            if small { 2 } else { 0 },
            dfd_at as u32,
            dfd.len() as u32,
            if keys.is_empty() { 0 } else { keys_at as u32 },
            keys.len() as u32,
        ] {
            out.extend(v.to_le_bytes());
        }
        // No global data.
        out.extend([0; 16]);
        for (place, (data, raw)) in places.iter().zip(&levels) {
            for v in [*place, data.len(), *raw] {
                out.extend((v as u64).to_le_bytes());
            }
        }
        out.extend(dfd);
        out.extend(keys);
        for (place, (data, _)) in places.iter().zip(&levels).rev() {
            out.resize(*place, 0);
            out.extend_from_slice(data);
        }
        Ok(out)
    }

    /// Names and values, sorted by name as they must be.
    fn keys(&self, options: &Ktx2Options<'_>, split_up: &[bool]) -> Result<Vec<u8>> {
        let info = self.info();
        let text = |s: &str| [s.as_bytes(), &[0]].concat();
        let mut keys: Vec<(String, Vec<u8>)> = Vec::new();
        for (key, value) in &info.tags {
            // Names that start this way are KTX's to give.
            if !key.is_empty() && !key.contains('\0') && !key.starts_with("KTX") && !OWN.contains(&&key[..]) {
                keys.push((key.clone(), text(value)));
            }
        }
        let own = concat!("pixelsmelt ", env!("CARGO_PKG_VERSION"));
        keys.push(("KTXwriter".into(), text(options.writer.unwrap_or(own))));
        if !info.upright {
            let way = match info.orientation {
                2 => "ld",
                3 => "lu",
                4 => "ru",
                _ => bail!(Unsupported, "KTX2 can't say that an image needs a quarter turn"),
            };
            keys.push(("KTXorientation".into(), text(way)));
        }
        let gray_alpha = matches!(info.format, Format::Plain(Channels::GrayAlpha, _)).then_some(*b"rrrg");
        if let Some(s) = info.swizzle.or(gray_alpha) {
            keys.push(("KTXswizzle".into(), text(&String::from_utf8_lossy(&s))));
        }
        if split_up.contains(&true) {
            let marks: String = split_up.iter().map(|&s| if s { '1' } else { '0' }).collect();
            keys.push((split::KEY.into(), text(&marks)));
        }
        if let Some(a) = &info.animation {
            // One length for every frame, which is all it has. Lengths of their own go under a name of ours.
            let mean = a.duration() / info.shape.frames;
            let (length, per) = match u32::try_from(mean.as_nanos()) {
                Ok(n) => (n, 1_000_000_000),
                Err(_) => (u32::try_from(mean.as_millis()).unwrap_or(u32::MAX), 1000),
            };
            let plays = a.plays.map_or(0, std::num::NonZeroU32::get);
            keys.push((
                "KTXanimData".into(),
                [length, per, plays].iter().flat_map(|v| v.to_le_bytes()).collect(),
            ));
            if a.delays.iter().any(|d| *d != a.delays[0]) {
                let each: Vec<String> = a.delays.iter().map(|d| d.as_micros().to_string()).collect();
                keys.push((DELAYS.into(), text(&each.join(" "))));
            }
        }
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        keys.dedup_by(|a, b| a.0 == b.0);
        let mut out = Vec::new();
        for (key, value) in keys {
            out.extend(((key.len() + 1 + value.len()) as u32).to_le_bytes());
            out.extend(key.as_bytes());
            out.push(0);
            out.extend(value);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        Ok(out)
    }
}

/// The least that's a whole number of both `n` and 4.
fn lcm4(n: usize) -> usize {
    match n % 4 {
        0 => n,
        2 => n * 2,
        _ => n * 4,
    }
}

const SIGNED: u8 = 0x40;
const FLOAT: u8 = 0x80;
const ALPHA: u8 = 15;

/// The data format descriptor, which says what's in a pixel or block bit by bit.
fn describe(image: &Image, vk: u32, compressed: bool) -> Vec<u8> {
    let info = image.info();
    let format = info.format;
    // Alpha doesn't have the curve that colors do.
    let alpha = if info.color.transfer == Transfer::Srgb {
        ALPHA | 0x10
    } else {
        ALPHA
    };
    // Where each part starts, its bits, and what it is.
    let mut parts: Vec<(u16, u8, u8)> = Vec::new();
    let model = match format {
        Format::Plain(c, s) => {
            let kind = match s {
                Sample::U8 | Sample::U16 => 0,
                Sample::S8 | Sample::S16 => SIGNED,
                Sample::F16 | Sample::F32 => SIGNED | FLOAT,
            };
            let bits = s.bytes() as u16 * 8;
            for i in 0..c.count() as u16 {
                let what = if i == 3 { alpha } else { i as u8 };
                parts.push((i * bits, bits as u8, what | kind));
            }
            1
        }
        Format::Block(b) => {
            let (model, list): (u8, &[(u16, u8, u8)]) = match b {
                // One that says it has alpha, and one that doesn't.
                Block::Bc1 if matches!(vk, 133 | 134) => (128, &[(0, 64, 1)]),
                Block::Bc1 => (128, &[(0, 64, 0)]),
                Block::Bc2 => (129, &[(0, 64, alpha), (64, 64, 0)]),
                Block::Bc3 => (130, &[(0, 64, alpha), (64, 64, 0)]),
                Block::Bc4 => (131, &[(0, 64, 0)]),
                Block::Bc4S => (131, &[(0, 64, SIGNED)]),
                Block::Bc5 => (132, &[(0, 64, 0), (64, 64, 1)]),
                Block::Bc5S => (132, &[(0, 64, SIGNED), (64, 64, 1 | SIGNED)]),
                Block::Bc6h => (133, &[(0, 128, FLOAT)]),
                Block::Bc6hS => (133, &[(0, 128, FLOAT | SIGNED)]),
                Block::Bc7 => (134, &[(0, 128, 0)]),
                Block::Etc1 | Block::Etc2 => (161, &[(0, 64, 2)]),
                Block::Etc2A1 => (161, &[(0, 64, 2), (0, 64, alpha)]),
                Block::Etc2A8 => (161, &[(0, 64, alpha), (64, 64, 2)]),
                Block::EacR11 => (161, &[(0, 64, 0)]),
                Block::EacR11S => (161, &[(0, 64, SIGNED)]),
                Block::EacRg11 => (161, &[(0, 64, 0), (64, 64, 1)]),
                Block::EacRg11S => (161, &[(0, 64, SIGNED), (64, 64, 1 | SIGNED)]),
                Block::Astc(..) => (162, &[(0, 128, 0)]),
                Block::Pvrtc2Bpp | Block::Pvrtc4Bpp => (164, &[(0, 64, 0)]),
            };
            parts.extend(list);
            model
        }
    };
    let size = 24 + 16 * parts.len() as u32;
    let mut out = Vec::new();
    out.extend((size + 4).to_le_bytes());
    // Khronos's own, version 2.
    out.extend(0u32.to_le_bytes());
    out.extend((2 | size << 16).to_le_bytes());
    let primaries = match info.color.primaries {
        Primaries::Bt709 => 1,
        Primaries::Bt2020 => 4,
        Primaries::DisplayP3 => 10,
        Primaries::AdobeRgb => 11,
        Primaries::Other => 0,
    };
    let transfer = match info.color.transfer {
        Transfer::Linear => 1,
        Transfer::Srgb => 2,
        Transfer::Hlg => 8,
        Transfer::Pq => 10,
        Transfer::Gamma(_) => 0,
    };
    out.extend([model, primaries, transfer, u8::from(info.alpha == Alpha::Premultiplied)]);
    let (w, h) = format.unit_size();
    out.extend([w as u8 - 1, h as u8 - 1, 0, 0]);
    out.push(if compressed { 0 } else { format.unit_bytes() as u8 });
    out.extend([0; 7]);
    for (at, bits, what) in parts {
        out.extend(at.to_le_bytes());
        out.extend([bits - 1, what, 0, 0, 0, 0]);
        // What stands for 0 (or -1) and for 1.
        let half = 1u32 << (bits.min(32) - 1);
        let (low, high) = match what & (FLOAT | SIGNED) {
            0 => (0, half | (half - 1)),
            // The whole block's range, or a number's, which leaves out the one below -1.
            SIGNED if format.is_block() => (0x8000_0000, 0x7FFF_FFFF),
            SIGNED => ((1 - half.cast_signed()).cast_unsigned(), half - 1),
            FLOAT => (0, 1f32.to_bits()),
            _ => ((-1f32).to_bits(), 1f32.to_bits()),
        };
        out.extend(low.to_le_bytes());
        out.extend(high.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::time::Duration;

    use super::*;
    use crate::format::ASTC_SIZES;
    use crate::{Animation, Info, Shape};

    fn formats() -> Vec<Format> {
        use Block as B;
        let mut out = Vec::new();
        for c in [
            Channels::Gray,
            Channels::GrayAlpha,
            Channels::Rg,
            Channels::Rgb,
            Channels::Rgba,
        ] {
            for s in [
                Sample::U8,
                Sample::U16,
                Sample::S8,
                Sample::S16,
                Sample::F16,
                Sample::F32,
            ] {
                out.push(Format::Plain(c, s));
            }
        }
        let blocks = [
            B::Bc1,
            B::Bc2,
            B::Bc3,
            B::Bc4,
            B::Bc4S,
            B::Bc5,
            B::Bc5S,
            B::Bc6h,
            B::Bc6hS,
            B::Bc7,
            B::Etc2,
            B::Etc2A1,
            B::Etc2A8,
            B::EacR11,
            B::EacR11S,
            B::EacRg11,
            B::EacRg11S,
            B::Pvrtc2Bpp,
            B::Pvrtc4Bpp,
        ];
        out.extend(
            blocks
                .into_iter()
                .chain(ASTC_SIZES.map(|(w, h)| B::Astc(w, h)))
                .map(Format::Block),
        );
        out
    }

    fn image(format: Format, shape: Shape) -> Image {
        let info = Info::new(format, shape);
        let mut seed = 1u32;
        let data = (0..info.bytes())
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        Image::new(info, data).unwrap()
    }

    #[test]
    fn every_format_and_shape() {
        for format in formats() {
            for shape in [
                Shape::flat(9, 5),
                Shape {
                    levels: 4,
                    faces: 6,
                    layers: 2,
                    ..Shape::flat(12, 12)
                },
                Shape {
                    levels: 3,
                    ..Shape::volume(8, 4, 5)
                },
                Shape {
                    frames: 3,
                    ..Shape::flat(4, 4)
                },
            ] {
                let mut image = image(format, shape);
                if let Some(a) = &mut image.info.animation {
                    a.plays = NonZeroU32::new(4);
                    a.declared = true;
                }
                image.info.color.declared = true;
                image.info.tags = vec![("made.by".into(), "hand".into())];
                let back = crate::read(&image.to_ktx2().unwrap(), "").unwrap();
                assert!(back.is_whole());
                assert!(back.data() == image.data(), "{format} {shape:?}");
                let info = back.info();
                let want = image.info();
                assert_eq!(
                    (info.format, info.shape, info.alpha, &info.color, &info.animation),
                    (want.format, want.shape, want.alpha, &want.color, &want.animation)
                );
                assert!(info.tags.contains(&("made.by".into(), "hand".into())));
            }
        }
    }

    #[test]
    fn what_can_not_be_said() {
        let mut turned = image(Format::Block(Block::Bc7), Shape::flat(8, 4));
        (turned.info.orientation, turned.info.upright) = (4, false);
        let back = crate::read(&turned.to_ktx2().unwrap(), "").unwrap();
        assert_eq!((back.info().orientation, back.info().upright), (4, false));
        assert_eq!(back.data(), turned.data());
        turned.info.orientation = 6;
        assert!(turned.to_ktx2().is_err());
        assert!(
            image(
                Format::GRAY8,
                Shape {
                    frames: 2,
                    layers: 2,
                    ..Shape::flat(1, 1)
                }
            )
            .to_ktx2()
            .is_err()
        );
    }

    #[test]
    fn frames_of_different_lengths() {
        let mut image = image(
            Format::RGBA8,
            Shape {
                frames: 3,
                ..Shape::flat(2, 2)
            },
        );
        let delays = [40, 100, 2500].map(Duration::from_millis).to_vec();
        image.info.animation = Some(Animation {
            delays,
            plays: None,
            declared: true,
        });
        let back = crate::read(&image.to_ktx2().unwrap(), "").unwrap();
        assert_eq!(back.info().animation, image.info().animation);
    }
}
