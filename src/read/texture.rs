//! What the texture containers (DDS, KTX, KTX2, PVR, VTF) share: the ways they hold pixels, the numbers they give them,
//! and putting their pieces in the order images have them here.

use std::borrow::Cow;

use crate::bytes::{can_make, le_to_native, scale8, scale16, size};
use crate::error::{Result, ensure};
use crate::format::ASTC_SIZES;
use crate::load::Pixels;
use crate::{Block, Channels, Format, Part, Sample, Shape, half};

/// How a texture file holds pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stored {
    /// As images here have them, but little-endian.
    As(Format),
    /// Pixels of this many bytes, and the byte each channel is, or [`FULL`].
    Order(u8, Channels, [u8; 4], &'static str),
    /// Pixels in a little-endian number of this many bytes, and the bits of it each channel is.
    Bits(u8, Channels, [u32; 4], &'static str),
    /// 11-bit floats for red (the low bits) and green, and a 10-bit one for blue.
    Rg11B10F,
    /// 9 bits each of red (the low bits), green and blue, and 5 of an exponent they share.
    Rgb9E5,
}

/// A channel in [`Stored::Order`] that's always 255.
pub(super) const FULL: u8 = 255;

const fn plain(c: Channels, s: Sample) -> Stored {
    Stored::As(Format::Plain(c, s))
}

const fn block(b: Block) -> Stored {
    Stored::As(Format::Block(b))
}

pub(super) const RGBA8: Stored = Stored::As(Format::RGBA8);
pub(super) const RGB8: Stored = Stored::As(Format::RGB8);
pub(super) const R8: Stored = Stored::As(Format::GRAY8);
pub(super) const RG8: Stored = Stored::As(Format::RG8);
pub(super) const LA8: Stored = Stored::As(Format::GRAY_ALPHA8);
pub(super) const A8: Stored = Stored::Order(1, Channels::GrayAlpha, [FULL, 0, 0, 0], "A8");
pub(super) const BGRA8: Stored = Stored::Order(4, Channels::Rgba, [2, 1, 0, 3], "BGRA8");
pub(super) const BGRX8: Stored = Stored::Order(4, Channels::Rgb, [2, 1, 0, 0], "BGRX8");
pub(super) const RGBX8: Stored = Stored::Order(4, Channels::Rgb, [0, 1, 2, 0], "RGBX8");
pub(super) const BGR8: Stored = Stored::Order(3, Channels::Rgb, [2, 1, 0, 0], "BGR8");
pub(super) const ABGR8: Stored = Stored::Order(4, Channels::Rgba, [3, 2, 1, 0], "ABGR8");
pub(super) const ARGB8: Stored = Stored::Order(4, Channels::Rgba, [1, 2, 3, 0], "ARGB8");
pub(super) const RGB565: Stored = Stored::Bits(2, Channels::Rgb, [0xF800, 0x07E0, 0x001F, 0], "RGB565");
pub(super) const BGR565: Stored = Stored::Bits(2, Channels::Rgb, [0x001F, 0x07E0, 0xF800, 0], "BGR565");
/// Alpha in the high bit, then red.
pub(super) const ARGB1555: Stored = Stored::Bits(2, Channels::Rgba, [0x7C00, 0x03E0, 0x001F, 0x8000], "ARGB1555");
pub(super) const XRGB1555: Stored = Stored::Bits(2, Channels::Rgb, [0x7C00, 0x03E0, 0x001F, 0], "XRGB1555");
/// Red in the high bits, alpha in the lowest.
pub(super) const RGBA5551: Stored = Stored::Bits(2, Channels::Rgba, [0xF800, 0x07C0, 0x003E, 0x0001], "RGBA5551");
pub(super) const BGRA5551: Stored = Stored::Bits(2, Channels::Rgba, [0x003E, 0x07C0, 0xF800, 0x0001], "BGRA5551");
pub(super) const ARGB4: Stored = Stored::Bits(2, Channels::Rgba, [0x0F00, 0x00F0, 0x000F, 0xF000], "ARGB4444");
pub(super) const ABGR4: Stored = Stored::Bits(2, Channels::Rgba, [0x000F, 0x00F0, 0x0F00, 0xF000], "ABGR4444");
pub(super) const RGBA4: Stored = Stored::Bits(2, Channels::Rgba, [0xF000, 0x0F00, 0x00F0, 0x000F], "RGBA4444");
pub(super) const BGRA4: Stored = Stored::Bits(2, Channels::Rgba, [0x00F0, 0x0F00, 0xF000, 0x000F], "BGRA4444");
/// Red in the low bits.
pub(super) const RGB10A2: Stored =
    Stored::Bits(4, Channels::Rgba, [0x3FF, 0x3FF << 10, 0x3FF << 20, 3 << 30], "RGB10A2");
pub(super) const BGR10A2: Stored =
    Stored::Bits(4, Channels::Rgba, [0x3FF << 20, 0x3FF << 10, 0x3FF, 3 << 30], "BGR10A2");

impl Stored {
    /// What images here have the pixels as.
    pub fn format(self) -> Format {
        match self {
            Self::As(f) => f,
            Self::Order(_, c, ..) => Format::Plain(c, Sample::U8),
            Self::Bits(_, c, masks, _) => {
                let wide = masks.iter().any(|m| m.count_ones() > 8);
                Format::Plain(c, if wide { Sample::U16 } else { Sample::U8 })
            }
            Self::Rg11B10F | Self::Rgb9E5 => Format::Plain(Channels::Rgb, Sample::F16),
        }
    }

    pub fn name(self) -> Cow<'static, str> {
        match self {
            Self::As(f) => f.to_string().into(),
            Self::Order(.., name) | Self::Bits(.., name) => name.into(),
            Self::Rg11B10F => "RG11B10F".into(),
            Self::Rgb9E5 => "RGB9E5".into(),
        }
    }

    /// Bytes of a pixel, or of a block.
    pub fn unit_bytes(self) -> usize {
        match self {
            Self::As(f) => f.unit_bytes(),
            Self::Order(n, ..) | Self::Bits(n, ..) => n.into(),
            Self::Rg11B10F | Self::Rgb9E5 => 4,
        }
    }

    /// Bytes `w` by `h` by `d` pixels take in the file.
    pub fn bytes(self, (w, h, d): (u32, u32, u32)) -> u64 {
        match self {
            Self::As(f) => f.bytes(w, h, d),
            _ => (u64::from(w) * u64::from(h))
                .saturating_mul(u64::from(d))
                .saturating_mul(self.unit_bytes() as u64),
        }
    }

    /// Puts pixels as they should be onto `out`.
    pub fn read(self, src: &[u8], out: &mut Vec<u8>) {
        match self {
            Self::As(f) => {
                let at = out.len();
                out.extend_from_slice(src);
                if let Format::Plain(_, s) = f {
                    le_to_native(&mut out[at..], s.bytes());
                }
            }
            Self::Order(n, c, order, _) => {
                let src = src.chunks_exact(n.into());
                // The usual ones by themselves, as they're most of what there is.
                match (n, c.count(), order) {
                    (4, 4, [2, 1, 0, 3]) => out.extend(src.flat_map(|p| [p[2], p[1], p[0], p[3]])),
                    (_, 3, [2, 1, 0, _]) => out.extend(src.flat_map(|p| [p[2], p[1], p[0]])),
                    (_, count, _) => {
                        let of = |p: &[u8], i: u8| p.get(usize::from(i)).copied().unwrap_or(255);
                        out.extend(src.flat_map(|p| order[..count].iter().map(move |&i| of(p, i))));
                    }
                }
            }
            Self::Bits(n, c, masks, _) => {
                let wide = self.format() == Format::Plain(c, Sample::U16);
                // Each channel's mask, how far down to shift it, and its width.
                let of = masks.map(|m| (m, m.trailing_zeros().min(31), m.count_ones()));
                let mut put = |v: u32| {
                    for (m, shift, bits) in &of[..c.count()] {
                        let v = (v & m) >> shift;
                        if wide {
                            out.extend(scale16(v, *bits).to_ne_bytes());
                        } else {
                            out.push(scale8(v, *bits));
                        }
                    }
                };
                match n {
                    1 => src.iter().for_each(|&v| put(v.into())),
                    2 => src
                        .as_chunks()
                        .0
                        .iter()
                        .for_each(|v| put(u16::from_le_bytes(*v).into())),
                    3 => src
                        .as_chunks()
                        .0
                        .iter()
                        .for_each(|&[a, b, c]| put(u32::from_le_bytes([a, b, c, 0]))),
                    _ => src.as_chunks().0.iter().for_each(|v| put(u32::from_le_bytes(*v))),
                }
            }
            Self::Rg11B10F | Self::Rgb9E5 => {
                for v in src.as_chunks().0 {
                    let v = u32::from_le_bytes(*v);
                    let rgb = if self == Self::Rgb9E5 {
                        half::shared(v)
                    } else {
                        [
                            half::small(v & 0x7FF, 6),
                            half::small(v >> 11 & 0x7FF, 6),
                            half::small(v >> 22, 5),
                        ]
                    };
                    out.extend(rgb.iter().flat_map(|&c| half::from_f32(c).to_ne_bytes()));
                }
            }
        }
    }
}

/// The parts of a texture that are wanted, one after another. `find` gives the bytes of each, as many as there are:
/// the first must be at least half there, and what's missing from the rest is zero.
///
/// `have` is how many bytes there are in all.
pub(super) fn gather<'a>(
    stored: Stored,
    want: &Shape,
    have: usize,
    mut find: impl FnMut(Part) -> Cow<'a, [u8]>,
) -> Result<Pixels> {
    let format = stored.format();
    let need = size(want.bytes(format));
    // Every byte of a file makes 4 at the most, and a file with only its largest level is a file.
    can_make(need, have, 8)?;
    let mut data = Vec::with_capacity(need);
    let mut whole = true;
    for part in want.parts() {
        let end = data.len() + size(want.level_bytes(format, part.level));
        let n = size(stored.bytes(want.level_size(part.level)));
        let piece = find(part);
        ensure!(
            !data.is_empty() || piece.len() >= n.div_ceil(2),
            Truncated,
            "the file is cut short"
        );
        whole &= piece.len() >= n;
        let piece = &piece[..piece.len().min(n)];
        stored.read(
            &piece[..piece.len() / stored.unit_bytes() * stored.unit_bytes()],
            &mut data,
        );
        data.resize(end, 0);
    }
    Ok(Pixels { data, whole })
}

/// The names and values both versions of KTX have after their header. Values that aren't text are left out.
pub(super) fn tags(mut b: &[u8], big: bool) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some((n, rest)) = b.split_first_chunk::<4>() {
        let n = size(if big {
            u32::from_be_bytes(*n)
        } else {
            u32::from_le_bytes(*n)
        });
        let pair = &rest[..n.min(rest.len())];
        if let Some(end) = pair.iter().position(|&c| c == 0) {
            let value = pair[end + 1..].strip_suffix(&[0]).unwrap_or(&pair[end + 1..]);
            if let (Ok(key), Ok(value)) = (str::from_utf8(&pair[..end]), str::from_utf8(value))
                && !value.contains('\0')
            {
                out.push((key.to_owned(), value.to_owned()));
            }
        }
        b = rest.get(n.saturating_add(3) & !3..).unwrap_or_default();
    }
    out
}

/// `n` channels of these samples.
pub(super) fn of(n: usize, s: Sample) -> Stored {
    let c = [Channels::Gray, Channels::Rg, Channels::Rgb, Channels::Rgba][n - 1];
    plain(c, s)
}

/// What a `VkFormat` is, and whether its colors have the sRGB curve.
pub(super) fn of_vk(vk: u32) -> Option<(Stored, bool)> {
    use Sample::{F16, F32, S8, S16, U16};
    let linear = |s| Some((s, false));
    linear(match vk {
        2 => RGBA4,
        3 => BGRA4,
        4 => RGB565,
        5 => BGR565,
        6 => RGBA5551,
        7 => BGRA5551,
        8 => ARGB1555,
        9 | 13 => R8,
        10 => of(1, S8),
        15 => return Some((R8, true)),
        16 | 20 => RG8,
        17 => of(2, S8),
        22 => return Some((RG8, true)),
        23 | 27 => RGB8,
        24 => of(3, S8),
        29 => return Some((RGB8, true)),
        30 => BGR8,
        36 => return Some((BGR8, true)),
        37 | 41 | 51 => RGBA8,
        38 | 52 => of(4, S8),
        43 | 57 => return Some((RGBA8, true)),
        44 => BGRA8,
        50 => return Some((BGRA8, true)),
        58 => BGR10A2,
        64 => RGB10A2,
        70 | 74 => of(1, U16),
        71 => of(1, S16),
        76 => of(1, F16),
        77 | 81 => of(2, U16),
        78 => of(2, S16),
        83 => of(2, F16),
        84 | 88 => of(3, U16),
        85 => of(3, S16),
        90 => of(3, F16),
        91 | 95 => of(4, U16),
        92 => of(4, S16),
        97 => of(4, F16),
        100 => of(1, F32),
        103 => of(2, F32),
        106 => of(3, F32),
        109 => of(4, F32),
        122 => Stored::Rg11B10F,
        123 => Stored::Rgb9E5,
        1_000_340_000 => ARGB4,
        1_000_340_001 => ABGR4,
        1_000_470_001 => A8,
        1_000_054_000 => block(Block::Pvrtc2Bpp),
        1_000_054_001 => block(Block::Pvrtc4Bpp),
        1_000_054_004 => return Some((block(Block::Pvrtc2Bpp), true)),
        1_000_054_005 => return Some((block(Block::Pvrtc4Bpp), true)),
        131..=184 => {
            let (b, srgb) = block_of_vk(vk)?;
            return Some((block(b), srgb));
        }
        _ => return None,
    })
}

/// The `VkFormat`s of blocks, UNORM first where there's an sRGB one after it. BC1 with alpha is 133.
const VK_BLOCKS: [(u32, Block, bool); 19] = [
    (133, Block::Bc1, true),
    (135, Block::Bc2, true),
    (137, Block::Bc3, true),
    (139, Block::Bc4, false),
    (140, Block::Bc4S, false),
    (141, Block::Bc5, false),
    (142, Block::Bc5S, false),
    (143, Block::Bc6h, false),
    (144, Block::Bc6hS, false),
    (145, Block::Bc7, true),
    (147, Block::Etc2, true),
    (147, Block::Etc1, true),
    (149, Block::Etc2A1, true),
    (151, Block::Etc2A8, true),
    (153, Block::EacR11, false),
    (154, Block::EacR11S, false),
    (155, Block::EacRg11, false),
    (156, Block::EacRg11S, false),
    // Without its alpha.
    (131, Block::Bc1, true),
];

fn block_of_vk(vk: u32) -> Option<(Block, bool)> {
    if vk >= 157 {
        let (w, h) = *ASTC_SIZES.get((vk as usize - 157) / 2)?;
        return Some((Block::Astc(w, h), vk.is_multiple_of(2)));
    }
    let find = |vk| VK_BLOCKS.iter().find(|b| b.0 == vk);
    match find(vk) {
        Some(b) => Some((b.1, false)),
        None => find(vk - 1).filter(|b| b.2).map(|b| (b.1, true)),
    }
}

/// The `VkFormat` a format is written as.
#[cfg(feature = "ktx2")]
pub(crate) fn to_vk(format: Format, srgb: bool, alpha: bool) -> Option<u32> {
    let srgb = u32::from(srgb);
    Some(match format {
        Format::Block(Block::Astc(w, h)) => {
            157 + 2 * ASTC_SIZES.iter().position(|&s| s == (w, h)).map_or(0, |i| i as u32) + srgb
        }
        Format::Block(Block::Bc1) if !alpha => 131 + srgb,
        Format::Block(Block::Pvrtc2Bpp) => 1_000_054_000 + 4 * srgb,
        Format::Block(Block::Pvrtc4Bpp) => 1_000_054_001 + 4 * srgb,
        Format::Block(b) => {
            let (vk, _, has) = VK_BLOCKS.iter().find(|v| v.1 == b)?;
            vk + if *has { srgb } else { 0 }
        }
        Format::Plain(c, s) => {
            // Gray and alpha are red and green, with a swizzle to say so.
            let n = c.count() as u32 - 1;
            match s {
                Sample::U8 => [[9, 15], [16, 22], [23, 29], [37, 43]][n as usize][srgb as usize],
                Sample::S8 => [10, 17, 24, 38][n as usize],
                Sample::U16 => 70 + 7 * n,
                Sample::S16 => 71 + 7 * n,
                Sample::F16 => 76 + 7 * n,
                Sample::F32 => 100 + 3 * n,
            }
        }
    })
}

/// What a `DXGI_FORMAT` is, and whether the file says its colors have the sRGB curve or not. Most don't say: a
/// format that isn't marked sRGB is used for pictures all the same.
#[cfg(feature = "dds")]
pub(super) fn of_dxgi(dxgi: u32) -> Option<(Stored, bool)> {
    use Sample::{F16, F32, S8, S16, U16};
    let s = match dxgi {
        2 => of(4, F32),
        6 => of(3, F32),
        10 => of(4, F16),
        11 | 12 => of(4, U16),
        13 => of(4, S16),
        16 => of(2, F32),
        24 => RGB10A2,
        26 => Stored::Rg11B10F,
        27..=30 => RGBA8,
        31 => of(4, S8),
        34 => of(2, F16),
        35 | 36 => of(2, U16),
        37 => of(2, S16),
        41 => of(1, F32),
        49 | 50 => RG8,
        51 => of(2, S8),
        54 => of(1, F16),
        56 | 57 => of(1, U16),
        58 => of(1, S16),
        61 | 62 => R8,
        63 => of(1, S8),
        65 => A8,
        67 => Stored::Rgb9E5,
        70..=72 => block(Block::Bc1),
        73..=75 => block(Block::Bc2),
        76..=78 => block(Block::Bc3),
        79 | 80 => block(Block::Bc4),
        81 => block(Block::Bc4S),
        82 | 83 => block(Block::Bc5),
        84 => block(Block::Bc5S),
        85 => RGB565,
        86 => ARGB1555,
        87 | 90 | 91 => BGRA8,
        88 | 92 | 93 => BGRX8,
        94 | 95 => block(Block::Bc6h),
        96 => block(Block::Bc6hS),
        97..=99 => block(Block::Bc7),
        115 => ARGB4,
        191 => RGBA4,
        _ => return None,
    };
    Some((s, matches!(dxgi, 29 | 72 | 75 | 78 | 91 | 93 | 99)))
}

/// What OpenGL's numbers for a compressed format are, and whether its colors have the sRGB curve.
#[cfg(feature = "ktx")]
pub(super) fn of_gl(internal: u32) -> Option<(Block, bool)> {
    Some(match internal {
        0x83F0 | 0x83F1 => (Block::Bc1, false),
        0x83F2 => (Block::Bc2, false),
        0x83F3 => (Block::Bc3, false),
        0x8C4C | 0x8C4D => (Block::Bc1, true),
        0x8C4E => (Block::Bc2, true),
        0x8C4F => (Block::Bc3, true),
        0x8DBB => (Block::Bc4, false),
        0x8DBC => (Block::Bc4S, false),
        0x8DBD => (Block::Bc5, false),
        0x8DBE => (Block::Bc5S, false),
        0x8E8C => (Block::Bc7, false),
        0x8E8D => (Block::Bc7, true),
        0x8E8E => (Block::Bc6hS, false),
        0x8E8F => (Block::Bc6h, false),
        0x8D64 => (Block::Etc1, false),
        0x9270 => (Block::EacR11, false),
        0x9271 => (Block::EacR11S, false),
        0x9272 => (Block::EacRg11, false),
        0x9273 => (Block::EacRg11S, false),
        0x9274 => (Block::Etc2, false),
        0x9275 => (Block::Etc2, true),
        0x9276 => (Block::Etc2A1, false),
        0x9277 => (Block::Etc2A1, true),
        0x9278 => (Block::Etc2A8, false),
        0x9279 => (Block::Etc2A8, true),
        0x8C01 | 0x8C03 => (Block::Pvrtc2Bpp, false),
        0x8C00 | 0x8C02 => (Block::Pvrtc4Bpp, false),
        0x8A54 | 0x8A56 => (Block::Pvrtc2Bpp, true),
        0x8A55 | 0x8A57 => (Block::Pvrtc4Bpp, true),
        0x93B0..=0x93BD | 0x93D0..=0x93DD => {
            let (w, h) = ASTC_SIZES[(internal & 0xF) as usize];
            (Block::Astc(w, h), internal >= 0x93D0)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: Stored, src: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        s.read(src, &mut out);
        assert_eq!(out.len(), s.format().unit_bytes() * (src.len() / s.unit_bytes()));
        out
    }

    #[test]
    fn packed_pixels() {
        assert_eq!(read(BGRA8, &[1, 2, 3, 4]), [3, 2, 1, 4]);
        assert_eq!(read(BGRX8, &[1, 2, 3, 4]), [3, 2, 1]);
        assert_eq!(read(ARGB8, &[1, 2, 3, 4]), [2, 3, 4, 1]);
        assert_eq!(read(ABGR8, &[1, 2, 3, 4]), [4, 3, 2, 1]);
        assert_eq!(read(A8, &[7]), [255, 7]);
        assert_eq!(read(RGB565, &0xF800u16.to_le_bytes()), [255, 0, 0]);
        assert_eq!(read(ARGB1555, &0x801Fu16.to_le_bytes()), [0, 0, 255, 255]);
        assert_eq!(read(RGBA4, &0xF0A5u16.to_le_bytes()), [255, 0, 170, 85]);
        let words = |b: Vec<u8>| {
            b.as_chunks()
                .0
                .iter()
                .map(|&b| u16::from_ne_bytes(b))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(read(RGB10A2, &(0x3FFu32 | 1 << 30).to_le_bytes())),
            [65535, 0, 0, 21845]
        );
        // 1.0 in each: an exponent of 15 and nothing after it.
        let one = 15 << 6 | 15 << 17 | 15u32 << 27;
        assert_eq!(words(read(Stored::Rg11B10F, &one.to_le_bytes())), [0x3C00; 3]);
        let one = 0x100 | 0x100 << 9 | 0x100 << 18 | 16u32 << 27;
        assert_eq!(words(read(Stored::Rgb9E5, &one.to_le_bytes())), [0x3C00; 3]);
    }

    #[cfg(feature = "ktx2")]
    #[test]
    fn vk_formats_go_there_and_back() {
        for vk in 0..200 {
            let Some((Stored::As(f), srgb)) = of_vk(vk) else {
                continue;
            };
            let back = to_vk(f, srgb, !matches!(vk, 131 | 132)).unwrap();
            // Whole numbers are read as fractions, and one packing is only another's name.
            assert!(
                back == vk || matches!(vk, 13 | 20 | 27 | 41 | 51 | 52 | 57 | 74 | 81 | 88 | 95),
                "{vk} {back}"
            );
        }
        for b in [Block::Pvrtc2Bpp, Block::Pvrtc4Bpp] {
            for srgb in [false, true] {
                let vk = to_vk(Format::Block(b), srgb, true).unwrap();
                assert_eq!(of_vk(vk), Some((block(b), srgb)));
            }
        }
        for (w, h) in ASTC_SIZES {
            let f = Format::Block(Block::Astc(w, h));
            assert_eq!(of_vk(to_vk(f, true, true).unwrap()), Some((Stored::As(f), true)));
        }
    }
}
