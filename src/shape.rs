//! What an image has and how much of it: [`Shape`], and [`Part`], which names one piece of it.

use std::ops::Range;

use crate::Format;

/// How much there is of an image along every way an image can extend.
///
/// Nearly every image is 1 along most of these. They multiply: an animated cube map with mipmaps has pixels for each
/// frame, face and level. The one meaning each has:
///
/// - `width`, `height`: pixels across and down the largest level.
/// - `depth`: slices of a volume, which a GPU blends between and which halve with each mipmap level.
/// - `levels`: mipmap levels, each half the size of the one before.
/// - `frames`: moments of an animation. Each is a whole picture.
/// - `layers`: separate pictures in one file, all the same size, that aren't moments in time: a texture array.
/// - `faces`: 6 for a cube map (+X, -X, +Y, -Y, +Z, -Z), otherwise 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "each is explained above, where they can be compared")]
pub struct Shape {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub levels: u32,
    pub frames: u32,
    pub layers: u32,
    pub faces: u32,
}

/// One piece of an image: a level of a face of a layer of a frame. The default is the first of each: the picture most
/// programs show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[allow(missing_docs, reason = "they're Shape's")]
pub struct Part {
    pub frame: u32,
    pub layer: u32,
    pub face: u32,
    pub level: u32,
}

/// What the tiles of a sheet are, for [`Image::cut`](crate::Image::cut).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Frames of an animation, each shown this long.
    Frames(std::time::Duration),
    /// Layers of a texture array.
    Layers,
    /// Slices of a volume.
    Slices,
}

impl Shape {
    /// A single flat picture.
    #[must_use]
    pub const fn flat(width: u32, height: u32) -> Self {
        Self::volume(width, height, 1)
    }

    /// A single volume.
    #[must_use]
    pub const fn volume(width: u32, height: u32, depth: u32) -> Self {
        Self {
            width,
            height,
            depth,
            levels: 1,
            frames: 1,
            layers: 1,
            faces: 1,
        }
    }

    /// The width, height and depth of a mipmap level.
    #[must_use]
    pub fn level_size(&self, level: u32) -> (u32, u32, u32) {
        let half = |v: u32| v.checked_shr(level).unwrap_or(0).max(1);
        (half(self.width), half(self.height), half(self.depth))
    }

    /// Levels there are down to a single pixel.
    #[must_use]
    pub fn full_levels(&self) -> u32 {
        32 - (self.width | self.height | self.depth).leading_zeros()
    }

    /// Pictures there are at each level: frames times layers times faces.
    #[must_use]
    pub fn pictures(&self) -> u64 {
        u64::from(self.frames)
            .saturating_mul(u64::from(self.layers))
            .saturating_mul(u64::from(self.faces))
    }

    /// Bytes one level of one picture takes.
    #[must_use]
    pub fn level_bytes(&self, format: Format, level: u32) -> u64 {
        let (w, h, d) = self.level_size(level);
        format.bytes(w, h, d)
    }

    /// Bytes one picture takes, with every level.
    #[must_use]
    pub fn picture_bytes(&self, format: Format) -> u64 {
        (0..self.levels.min(32)).fold(0, |sum: u64, l| sum.saturating_add(self.level_bytes(format, l)))
    }

    /// Bytes the whole image takes. It stops at `u64::MAX`.
    #[must_use]
    pub fn bytes(&self, format: Format) -> u64 {
        self.picture_bytes(format).saturating_mul(self.pictures())
    }

    /// Whether the image has this part.
    #[must_use]
    pub fn has(&self, part: Part) -> bool {
        part.frame < self.frames && part.layer < self.layers && part.face < self.faces && part.level < self.levels
    }

    /// Where a part's bytes are in [`Image::data`](crate::Image::data), or `None` for a part it doesn't have.
    ///
    /// Frames are outermost, then layers, faces and levels (largest first), and inside a level slices, rows and pixels,
    /// with no gaps.
    #[must_use]
    pub fn range(&self, format: Format, part: Part) -> Option<Range<usize>> {
        if !self.has(part) {
            return None;
        }
        let picture = (u64::from(part.frame) * u64::from(self.layers) + u64::from(part.layer))
            .checked_mul(u64::from(self.faces))?
            .checked_add(u64::from(part.face))?;
        let before = (0..part.level).try_fold(0u64, |sum, l| sum.checked_add(self.level_bytes(format, l)))?;
        let start = picture.checked_mul(self.picture_bytes(format))?.checked_add(before)?;
        let end = start.checked_add(self.level_bytes(format, part.level))?;
        Some(usize::try_from(start).ok()?..usize::try_from(end).ok()?)
    }

    /// Every part, in the order their bytes are.
    pub fn parts(&self) -> impl Iterator<Item = Part> + use<> {
        let s = *self;
        let mut next = s.has(Part::default()).then(Part::default);
        std::iter::from_fn(move || {
            let part = next?;
            let mut p = part;
            // As a clock's hands: once one has gone all the way round, the one before it moves.
            let hands = [
                (&mut p.level, s.levels),
                (&mut p.face, s.faces),
                (&mut p.layer, s.layers),
                (&mut p.frame, s.frames),
            ];
            let mut more = false;
            for (at, n) in hands {
                more = *at + 1 < n;
                *at = if more { *at + 1 } else { 0 };
                if more {
                    break;
                }
            }
            next = more.then_some(p);
            Some(part)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_follow_each_other_with_no_gaps() {
        let shape = Shape {
            width: 9,
            height: 5,
            depth: 3,
            levels: 4,
            frames: 2,
            layers: 3,
            faces: 6,
        };
        let format = Format::Block(crate::Block::Bc1);
        let mut at = 0;
        for part in shape.parts() {
            let r = shape.range(format, part).unwrap();
            assert_eq!(r.start, at);
            at = r.end;
        }
        assert_eq!(at as u64, shape.bytes(format));
        assert_eq!(shape.parts().count(), 4 * 2 * 3 * 6);
        assert_eq!(Shape { layers: 0, ..shape }.parts().count(), 0);
        assert_eq!(shape.level_size(1), (4, 2, 1));
        assert_eq!(shape.level_size(40), (1, 1, 1));
        assert_eq!(shape.full_levels(), 4);
        assert!(
            shape
                .range(
                    format,
                    Part {
                        level: 4,
                        ..Part::default()
                    }
                )
                .is_none()
        );
    }

    #[test]
    fn sizes_a_header_can_claim_do_not_overflow() {
        let shape = Shape {
            width: u32::MAX,
            height: u32::MAX,
            depth: u32::MAX,
            levels: u32::MAX,
            frames: u32::MAX,
            layers: u32::MAX,
            faces: 6,
        };
        assert_eq!(shape.bytes(Format::RGBA32F), u64::MAX);
    }
}
