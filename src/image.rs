//! An image: [`Info`], which says everything about it, and [`Image`], which has its pixels too.

use std::borrow::Cow;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::error::{Result, ensure};
use crate::{Format, Kind, Part, Shape};

/// Everything known about an image without its pixels. The same questions have the same answers whatever kind of file
/// it came in.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Info {
    /// The kind of file it came in, or `None` for an image made in memory.
    pub kind: Option<Kind>,
    /// How its pixels are held here.
    pub format: Format,
    /// How much of it there is: size, mipmaps, frames, layers, faces.
    pub shape: Shape,
    /// What the file has, when [`Loader::keep`](crate::Loader::keep) left some of it out: the first frame of an
    /// animation says here how many there are. `None` when all of it is here.
    pub cut_from: Option<Shape>,
    /// How the file held the pixels, for people to read: "8-bit palette", "BGR565", "BC7, Zstandard".
    pub stored: Cow<'static, str>,
    /// What its alpha means.
    pub alpha: Alpha,
    /// What its colors mean.
    pub color: Color,
    /// Its timing, exactly when it has more than one frame.
    pub animation: Option<Animation>,
    /// How the file says to turn the stored picture to show it upright, numbered as EXIF does: 1 for as it is, 2 to 4
    /// for flips and a half turn, 5 to 8 for those with width and height swapped.
    pub orientation: u8,
    /// Whether that's been done, so the pixels are as they should be shown. It's false for blocks that need turning,
    /// as blocks can't be turned, and when [`Loader::upright`](crate::Loader::upright) was turned off.
    pub upright: bool,
    /// Pictures of different sizes in the file: a TIFF's pages, an icon's sizes. This is one of them.
    pub pages: u32,
    /// Which of the pages this is, from 0.
    pub page: u32,
    /// What a shader should read each of red, green, blue and alpha from, when the file asks for something other than
    /// `rgba`: letters out of `rgba01`, as KTX writes them.
    pub swizzle: Option<[u8; 4]>,
    /// What else the file says that has no place above: a KTX file's keys, a lookup table's domain.
    pub tags: Vec<(String, String)>,
}

/// What an image's alpha channel means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Alpha {
    /// There's none, or what's there isn't to be used: every pixel is opaque.
    Opaque,
    /// Colors are as they'd be if opaque.
    Straight,
    /// Colors have been multiplied by alpha.
    Premultiplied,
}

/// What an image's color values mean.
#[derive(Debug, Clone, PartialEq)]
pub struct Color {
    /// How values become light.
    pub transfer: Transfer,
    /// Which red, green and blue they're of.
    pub primaries: Primaries,
    /// The ICC profile in the file, which is more exact than the two above when there is one.
    pub icc: Option<Vec<u8>>,
    /// Whether the file said so. Otherwise it's what files like it nearly always mean: sRGB for pictures, linear for
    /// floats, signed values and one- and two-channel blocks.
    pub declared: bool,
}

/// How color values become light.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Transfer {
    /// The sRGB curve.
    Srgb,
    /// They are amounts of light already.
    Linear,
    /// Raised to this power.
    Gamma(f32),
    /// Perceptual quantizer (SMPTE ST 2084), for HDR.
    Pq,
    /// Hybrid log-gamma, for HDR.
    Hlg,
}

/// The red, green and blue that color values are amounts of. The white point is D65 for all but `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Primaries {
    /// BT.709, which sRGB uses.
    Bt709,
    /// Display P3.
    DisplayP3,
    /// BT.2020.
    Bt2020,
    /// Adobe RGB (1998).
    AdobeRgb,
    /// Something else that the file has.
    Other,
}

/// When an animation's frames are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Animation {
    /// How long each frame is shown: as many as there are frames.
    pub delays: Vec<Duration>,
    /// How many times it plays, or `None` for ever.
    pub plays: Option<NonZeroU32>,
    /// Whether the file said how long. Some kinds of texture have frames and leave their speed to the game, and then
    /// this is false and the delays are a guess.
    pub declared: bool,
}

/// An image, with its pixels.
///
/// All of them are in one run of bytes, [`data`](Self::data), in the order [`Shape::range`] says. [`view`](Self::view)
/// finds one piece.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub(crate) info: Info,
    pub(crate) data: Vec<u8>,
    pub(crate) whole: bool,
}

/// One piece of an image: a mipmap level of one picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "they're Shape's and Format's")]
pub struct View<'a> {
    pub part: Part,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: Format,
    pub data: &'a [u8],
}

impl Color {
    /// sRGB, by assumption.
    #[must_use]
    pub const fn srgb() -> Self {
        Self::plain(Transfer::Srgb)
    }

    /// Linear light with sRGB's primaries, by assumption.
    #[must_use]
    pub const fn linear() -> Self {
        Self::plain(Transfer::Linear)
    }

    const fn plain(transfer: Transfer) -> Self {
        Self {
            transfer,
            primaries: Primaries::Bt709,
            icc: None,
            declared: false,
        }
    }

    /// What pixels of `format` mean in a file that doesn't say.
    #[must_use]
    pub fn assumed(format: Format) -> Self {
        use crate::{Channels, Sample};
        let (channels, sample) = match format {
            Format::Plain(c, s) => (c, s),
            // A picture is never kept in one- or two-channel blocks; a normal map or a mask is.
            Format::Block(b) => match b.plain() {
                (Channels::Gray | Channels::Rg, _) => return Self::linear(),
                plain => plain,
            },
        };
        match (channels, sample) {
            (Channels::Rg, _) | (_, Sample::F16 | Sample::F32 | Sample::S8 | Sample::S16) => Self::linear(),
            _ => Self::srgb(),
        }
    }

    /// The same, said by the file.
    #[must_use]
    pub fn declared(mut self) -> Self {
        self.declared = true;
        self
    }
}

impl Animation {
    /// `frames` frames of `delay` each, for ever.
    #[must_use]
    pub fn even(frames: u32, delay: Duration) -> Self {
        Self {
            delays: vec![delay; frames as usize],
            plays: None,
            declared: false,
        }
    }

    /// How long one time through takes.
    #[must_use]
    pub fn duration(&self) -> Duration {
        self.delays.iter().sum()
    }

    /// The frame shown at `time` since it started. After its last time through, that's the last frame.
    #[must_use]
    pub fn frame_at(&self, time: Duration) -> u32 {
        let last = self.delays.len().saturating_sub(1) as u32;
        let round = self.duration().as_nanos();
        if round == 0 {
            return 0;
        }
        if self
            .plays
            .is_some_and(|n| time.as_nanos() >= round * u128::from(n.get()))
        {
            return last;
        }
        let mut left = time.as_nanos() % round;
        for (i, d) in self.delays.iter().enumerate() {
            if left < d.as_nanos() {
                return i as u32;
            }
            left -= d.as_nanos();
        }
        last
    }
}

impl Info {
    /// What's known of an image of `format` and `shape` when nothing more is.
    #[must_use]
    pub fn new(format: Format, shape: Shape) -> Self {
        Self {
            kind: None,
            format,
            shape,
            cut_from: None,
            stored: Cow::Owned(format.to_string()),
            alpha: if format.has_alpha() {
                Alpha::Straight
            } else {
                Alpha::Opaque
            },
            color: Color::assumed(format),
            animation: (shape.frames > 1).then(|| Animation::even(shape.frames, Duration::from_millis(100))),
            orientation: 1,
            upright: true,
            pages: 1,
            page: 0,
            swizzle: None,
            tags: Vec::new(),
        }
    }

    pub(crate) fn stored(mut self, stored: impl Into<Cow<'static, str>>) -> Self {
        self.stored = stored.into();
        self
    }

    /// Whether it has more than one frame.
    #[must_use]
    pub fn is_animated(&self) -> bool {
        self.shape.frames > 1
    }

    /// Whether it's a volume, with slices.
    #[must_use]
    pub fn is_volume(&self) -> bool {
        self.shape.depth > 1
    }

    /// Whether it's a cube map (or several).
    #[must_use]
    pub fn is_cube(&self) -> bool {
        self.shape.faces == 6
    }

    /// Whether its alpha means anything. [`Image::transparency`] says whether any pixel uses it.
    #[must_use]
    pub fn has_alpha(&self) -> bool {
        self.alpha != Alpha::Opaque
    }

    /// The bytes its pixels take.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.shape.bytes(self.format)
    }
}

impl Image {
    /// An image of what `info` says, over pixels in the order [`Shape::range`] says.
    ///
    /// # Errors
    ///
    /// [`Invalid`](crate::ErrorKind::Invalid) when there aren't exactly as many bytes as that takes, or the animation
    /// doesn't have a delay for each frame.
    pub fn new(info: Info, data: Vec<u8>) -> Result<Self> {
        let need = info.bytes();
        ensure!(need > 0, Empty, "an image with no pixels");
        ensure!(
            data.len() as u64 == need,
            Invalid,
            "{} bytes for an image that takes {need}",
            data.len()
        );
        let delays = info.animation.as_ref().map_or(1, |a| a.delays.len());
        ensure!(
            delays == info.shape.frames as usize,
            Invalid,
            "{delays} delays for {} frames",
            info.shape.frames
        );
        Ok(Self {
            info,
            data,
            whole: true,
        })
    }

    /// A single flat picture.
    ///
    /// # Errors
    ///
    /// As [`Image::new`]'s.
    pub fn flat(format: Format, width: u32, height: u32, data: Vec<u8>) -> Result<Self> {
        Self::new(Info::new(format, Shape::flat(width, height)), data)
    }

    /// Everything about it but its pixels.
    #[must_use]
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// How its pixels are held.
    #[must_use]
    pub fn format(&self) -> Format {
        self.info.format
    }

    /// How much of it there is.
    #[must_use]
    pub fn shape(&self) -> Shape {
        self.info.shape
    }

    /// Pixels across.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.info.shape.width
    }

    /// Pixels down.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.info.shape.height
    }

    /// All of its pixels.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Its pixels to change.
    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Its info and pixels, apart.
    #[must_use]
    pub fn into_parts(self) -> (Info, Vec<u8>) {
        (self.info, self.data)
    }

    /// Whether all of it was in the file. When a file is cut short or damaged partway, the pixels it had are here and
    /// the rest are zero, and this is false.
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.whole
    }

    /// One piece of it, or `None` for one it doesn't have.
    #[must_use]
    pub fn view(&self, part: Part) -> Option<View<'_>> {
        let (width, height, depth) = self.info.shape.level_size(part.level);
        Some(View {
            part,
            width,
            height,
            depth,
            format: self.info.format,
            data: self.data.get(self.info.shape.range(self.info.format, part)?)?,
        })
    }

    /// Every piece of it, in the order their bytes are.
    pub fn views(&self) -> impl Iterator<Item = View<'_>> {
        self.info.shape.parts().filter_map(|p| self.view(p))
    }
}

impl<'a> View<'a> {
    /// Bytes from one row to the next (a row of blocks, for blocks).
    #[must_use]
    pub fn row_bytes(&self) -> usize {
        self.format.row_bytes(self.width)
    }

    /// Bytes from one slice of a volume to the next.
    #[must_use]
    pub fn slice_bytes(&self) -> usize {
        self.row_bytes() * self.format.rows(self.height) as usize
    }

    /// The rows (of blocks, for blocks), slice after slice.
    pub fn rows(&self) -> impl Iterator<Item = &'a [u8]> + use<'a> {
        self.data.chunks_exact(self.row_bytes().max(1))
    }

    /// One slice of a volume, or `None` past its last.
    #[must_use]
    pub fn slice(&self, z: u32) -> Option<&'a [u8]> {
        self.data.chunks_exact(self.slice_bytes().max(1)).nth(z as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_by_time() {
        let ms = Duration::from_millis;
        let mut a = Animation {
            delays: vec![ms(10), ms(0), ms(20)],
            plays: NonZeroU32::new(2),
            declared: true,
        };
        assert_eq!(a.duration(), ms(30));
        let at = |a: &Animation, t| a.frame_at(ms(t));
        assert_eq!(
            [at(&a, 0), at(&a, 9), at(&a, 10), at(&a, 29), at(&a, 30), at(&a, 60)],
            [0, 0, 2, 2, 0, 2]
        );
        a.plays = None;
        assert_eq!(at(&a, 60), 0);
        a.delays = vec![ms(0); 2];
        assert_eq!(at(&a, 5), 0);
    }

    #[test]
    fn sizes_must_agree() {
        assert!(Image::flat(Format::RGB8, 2, 2, vec![0; 12]).is_ok());
        assert!(Image::flat(Format::RGB8, 2, 2, vec![0; 11]).is_err());
        assert!(Image::flat(Format::RGB8, 0, 2, vec![]).is_err());
        let mut info = Info::new(
            Format::GRAY8,
            Shape {
                frames: 3,
                ..Shape::flat(1, 1)
            },
        );
        assert!(Image::new(info.clone(), vec![0; 3]).is_ok());
        info.animation = None;
        assert!(Image::new(info, vec![0; 3]).is_err());
    }
}
