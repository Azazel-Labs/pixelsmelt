//! How pixels are held: [`Format`], which is either plain [`Channels`] of [`Sample`]s or a GPU's [`Block`]s.

use std::fmt;

/// How an image's pixels are held in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    /// Pixel after pixel, each its channels in order, with nothing between pixels or rows. Samples wider than a byte
    /// are in the machine's own byte order.
    Plain(Channels, Sample),
    /// Blocks of pixels as a GPU reads them, kept exactly as the file has them.
    Block(Block),
}

/// The channels of a plain pixel, in order. Files that store them another way round (BGRA, ARGB) are put in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channels {
    /// One channel: brightness, or a mask, height or roughness.
    Gray,
    /// Brightness, then alpha.
    GrayAlpha,
    /// Red and green, as two-channel normal maps are stored.
    Rg,
    /// Red, green, blue.
    Rgb,
    /// Red, green, blue, alpha.
    Rgba,
}

/// The number type of a plain channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sample {
    /// 0 to 255 for 0 to 1.
    U8,
    /// 0 to 65535 for 0 to 1.
    U16,
    /// -127 to 127 for -1 to 1.
    S8,
    /// -32767 to 32767 for -1 to 1.
    S16,
    /// Half floats.
    F16,
    /// Floats.
    F32,
}

/// A block-compressed format that GPUs read as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Block {
    /// BC1 (DXT1): RGB, or RGB with holes.
    Bc1,
    /// BC2 (DXT2 and DXT3): RGB with 4-bit alpha.
    Bc2,
    /// BC3 (DXT4 and DXT5): RGB with smooth alpha.
    Bc3,
    /// BC4: one channel.
    Bc4,
    /// BC4, signed.
    Bc4S,
    /// BC5: two channels.
    Bc5,
    /// BC5, signed.
    Bc5S,
    /// BC6H: HDR RGB.
    Bc6h,
    /// BC6H, signed.
    Bc6hS,
    /// BC7: RGB or RGBA.
    Bc7,
    /// ETC1: RGB. Every ETC2 decoder reads it too.
    Etc1,
    /// ETC2 RGB.
    Etc2,
    /// ETC2 RGB with holes.
    Etc2A1,
    /// ETC2 RGB with EAC alpha.
    Etc2A8,
    /// EAC, one 11-bit channel.
    EacR11,
    /// EAC, one signed 11-bit channel.
    EacR11S,
    /// EAC, two 11-bit channels.
    EacRg11,
    /// EAC, two signed 11-bit channels.
    EacRg11S,
    /// ASTC with blocks this many pixels wide and high (4x4 to 12x12).
    Astc(u8, u8),
    /// PVRTC of 2 bits a pixel, in blocks of 8 by 4: RGB, or RGBA. PVRTC's blocks aren't in rows but in Z-order, there
    /// are at least two each way, and they can't be cut apart, as each pixel is made from the four around it.
    Pvrtc2Bpp,
    /// PVRTC of 4 bits a pixel, in blocks of 4 by 4.
    Pvrtc4Bpp,
}

/// ASTC's 2D block sizes, in the order every container numbers them.
pub(crate) const ASTC_SIZES: [(u8, u8); 14] = [
    (4, 4),
    (5, 4),
    (5, 5),
    (6, 5),
    (6, 6),
    (8, 5),
    (8, 6),
    (8, 8),
    (10, 5),
    (10, 6),
    (10, 8),
    (10, 10),
    (12, 10),
    (12, 12),
];

impl Channels {
    /// How many there are.
    #[must_use]
    pub const fn count(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::GrayAlpha | Self::Rg => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }

    /// Whether the last one is alpha.
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        matches!(self, Self::GrayAlpha | Self::Rgba)
    }
}

impl Sample {
    /// Bytes one takes.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::U8 | Self::S8 => 1,
            Self::U16 | Self::S16 | Self::F16 => 2,
            Self::F32 => 4,
        }
    }

    /// Whether it's a float, which can hold light brighter than white.
    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::F16 | Self::F32)
    }
}

impl Block {
    /// Pixels across and down one block.
    #[must_use]
    pub const fn size(self) -> (u32, u32) {
        match self {
            Self::Astc(w, h) => (w as u32, h as u32),
            Self::Pvrtc2Bpp => (8, 4),
            _ => (4, 4),
        }
    }

    /// Bytes one block takes.
    #[must_use]
    pub const fn bytes(self) -> usize {
        match self {
            Self::Bc1
            | Self::Bc4
            | Self::Bc4S
            | Self::Etc1
            | Self::Etc2
            | Self::Etc2A1
            | Self::EacR11
            | Self::EacR11S
            | Self::Pvrtc2Bpp
            | Self::Pvrtc4Bpp => 8,
            _ => 16,
        }
    }

    /// Whether it's PVRTC, whose blocks lean on each other.
    pub(crate) const fn is_pvrtc(self) -> bool {
        matches!(self, Self::Pvrtc2Bpp | Self::Pvrtc4Bpp)
    }

    /// The plain channels and samples it decompresses to: the least that holds everything a block can.
    #[must_use]
    pub const fn plain(self) -> (Channels, Sample) {
        match self {
            Self::Bc4 => (Channels::Gray, Sample::U8),
            Self::Bc4S => (Channels::Gray, Sample::S8),
            Self::Bc5 => (Channels::Rg, Sample::U8),
            Self::Bc5S => (Channels::Rg, Sample::S8),
            Self::Bc6h | Self::Bc6hS => (Channels::Rgb, Sample::F16),
            Self::Etc1 | Self::Etc2 => (Channels::Rgb, Sample::U8),
            Self::EacR11 => (Channels::Gray, Sample::U16),
            Self::EacR11S => (Channels::Gray, Sample::S16),
            Self::EacRg11 => (Channels::Rg, Sample::U16),
            Self::EacRg11S => (Channels::Rg, Sample::S16),
            _ => (Channels::Rgba, Sample::U8),
        }
    }
}

impl Format {
    /// 8-bit gray.
    pub const GRAY8: Self = Self::Plain(Channels::Gray, Sample::U8);
    /// 8-bit gray and alpha.
    pub const GRAY_ALPHA8: Self = Self::Plain(Channels::GrayAlpha, Sample::U8);
    /// 8-bit red and green.
    pub const RG8: Self = Self::Plain(Channels::Rg, Sample::U8);
    /// 8-bit RGB.
    pub const RGB8: Self = Self::Plain(Channels::Rgb, Sample::U8);
    /// 8-bit RGBA.
    pub const RGBA8: Self = Self::Plain(Channels::Rgba, Sample::U8);
    /// Half-float RGBA.
    pub const RGBA16F: Self = Self::Plain(Channels::Rgba, Sample::F16);
    /// Float RGB.
    pub const RGB32F: Self = Self::Plain(Channels::Rgb, Sample::F32);
    /// Float RGBA.
    pub const RGBA32F: Self = Self::Plain(Channels::Rgba, Sample::F32);

    /// Whether it's a GPU's blocks.
    #[must_use]
    pub const fn is_block(self) -> bool {
        matches!(self, Self::Block(_))
    }

    /// Whether it can hold alpha. Whether an image's alpha means anything is [`Info::alpha`](crate::Info::alpha).
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        match self {
            Self::Plain(c, _) => c.has_alpha(),
            Self::Block(b) => b.plain().0.has_alpha(),
        }
    }

    /// Whether it can hold light brighter than white.
    #[must_use]
    pub const fn is_hdr(self) -> bool {
        match self {
            Self::Plain(_, s) => s.is_float(),
            Self::Block(b) => b.plain().1.is_float(),
        }
    }

    /// Pixels across and down one unit of storage: a block, or a single pixel.
    #[must_use]
    pub const fn unit_size(self) -> (u32, u32) {
        match self {
            Self::Plain(..) => (1, 1),
            Self::Block(b) => b.size(),
        }
    }

    /// Bytes one unit of storage takes: a block, or a single pixel.
    #[must_use]
    pub const fn unit_bytes(self) -> usize {
        match self {
            Self::Plain(c, s) => c.count() * s.bytes(),
            Self::Block(b) => b.bytes(),
        }
    }

    /// Bytes from one row to the next (a row of blocks, for blocks).
    #[must_use]
    pub fn row_bytes(self, width: u32) -> usize {
        self.units(width, self.unit_size().0) as usize * self.unit_bytes()
    }

    /// Rows a slice `height` pixels high takes (rows of blocks, for blocks).
    #[must_use]
    pub fn rows(self, height: u32) -> u32 {
        self.units(height, self.unit_size().1)
    }

    /// Units `n` pixels take when each is `of` long.
    fn units(self, n: u32, of: u32) -> u32 {
        let least = match self {
            Self::Block(b) if b.is_pvrtc() && n > 0 => 2,
            _ => 0,
        };
        n.div_ceil(of).max(least)
    }

    /// Bytes `width` by `height` by `depth` pixels take. `u64`, as headers claim sizes no memory holds; it stops at
    /// `u64::MAX`.
    #[must_use]
    pub fn bytes(self, width: u32, height: u32, depth: u32) -> u64 {
        let (w, h) = self.unit_size();
        u64::from(self.units(width, w))
            .saturating_mul(u64::from(self.units(height, h)))
            .saturating_mul(u64::from(depth))
            .saturating_mul(self.unit_bytes() as u64)
    }
}

impl fmt::Display for Channels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Gray => "gray",
            Self::GrayAlpha => "gray+alpha",
            Self::Rg => "RG",
            Self::Rgb => "RGB",
            Self::Rgba => "RGBA",
        })
    }
}

impl fmt::Display for Sample {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::U8 => "8-bit",
            Self::U16 => "16-bit",
            Self::S8 => "signed 8-bit",
            Self::S16 => "signed 16-bit",
            Self::F16 => "half-float",
            Self::F32 => "float",
        })
    }
}

impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bc1 => "BC1",
            Self::Bc2 => "BC2",
            Self::Bc3 => "BC3",
            Self::Bc4 => "BC4",
            Self::Bc4S => "BC4 signed",
            Self::Bc5 => "BC5",
            Self::Bc5S => "BC5 signed",
            Self::Bc6h => "BC6H",
            Self::Bc6hS => "BC6H signed",
            Self::Bc7 => "BC7",
            Self::Etc1 => "ETC1",
            Self::Etc2 => "ETC2 RGB",
            Self::Etc2A1 => "ETC2 RGB A1",
            Self::Etc2A8 => "ETC2 RGBA",
            Self::EacR11 => "EAC R11",
            Self::EacR11S => "EAC R11 signed",
            Self::EacRg11 => "EAC RG11",
            Self::EacRg11S => "EAC RG11 signed",
            Self::Astc(w, h) => return write!(f, "ASTC {w}x{h}"),
            Self::Pvrtc2Bpp => "PVRTC 2bpp",
            Self::Pvrtc4Bpp => "PVRTC 4bpp",
        })
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Plain(c, s) => write!(f, "{s} {c}"),
            Self::Block(b) => b.fmt(f),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_round_up_to_blocks_and_never_overflow() {
        let bc1 = Format::Block(Block::Bc1);
        assert_eq!(bc1.bytes(5, 1, 1), 16);
        assert_eq!(bc1.row_bytes(5), 16);
        assert_eq!(Format::Block(Block::Astc(12, 10)).bytes(13, 11, 2), 128);
        assert_eq!(Format::RGB8.bytes(3, 2, 2), 36);
        // At least two each way.
        assert_eq!(Format::Block(Block::Pvrtc2Bpp).bytes(4, 4, 1), 32);
        assert_eq!(Format::Block(Block::Pvrtc4Bpp).bytes(16, 8, 1), 64);
        assert_eq!(Format::RGBA32F.bytes(u32::MAX, u32::MAX, u32::MAX), u64::MAX);
        assert_eq!(Format::Block(Block::Astc(8, 5)).to_string(), "ASTC 8x5");
        assert_eq!(Format::RGBA8.to_string(), "8-bit RGBA");
    }
}
