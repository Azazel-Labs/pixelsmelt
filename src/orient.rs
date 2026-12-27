//! Orientation: the turn or flip a camera records instead of moving its pixels, numbered as EXIF does.

use crate::error::{Result, ensure};
use crate::{Image, Shape};

/// The orientation (1 to 8) that EXIF data records, from its TIFF header on (a leading `Exif\0\0` is skipped); 1 when
/// it records none, or isn't EXIF.
#[allow(dead_code, reason = "only the kinds with EXIF use it")]
pub(crate) fn of_exif(exif: &[u8]) -> u8 {
    let find = || {
        let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
        let little = match tiff.get(..4)? {
            [b'I', b'I', 42, 0] => true,
            [b'M', b'M', 0, 42] => false,
            _ => return None,
        };
        let u16_at = |at: usize| -> Option<u16> {
            let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
            Some(if little {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            })
        };
        let u32_at = |at: usize| -> Option<u32> {
            let b: [u8; 4] = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
            Some(if little {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            })
        };
        let ifd = u32_at(4)? as usize;
        let entries = u16_at(ifd)? as usize;
        (0..entries).find_map(|k| {
            let entry = ifd.checked_add(2 + k * 12)?;
            // Tag 0x0112, a SHORT, its value in the entry itself.
            (u16_at(entry)? == 0x0112 && u16_at(entry + 2)? == 3)
                .then(|| u16_at(entry + 8))
                .flatten()
        })
    };
    find()
        .and_then(|o| u8::try_from(o).ok())
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1)
}

/// Where the pixel shown at (`x`, `y`) is stored, in a picture stored `w` by `h` and shown in orientation `o`.
fn stored_at(o: u8, w: isize, h: isize, x: isize, y: isize) -> (isize, isize) {
    match o {
        2 => (w - 1 - x, y),
        3 => (w - 1 - x, h - 1 - y),
        4 => (x, h - 1 - y),
        5 => (y, x),
        6 => (y, h - 1 - x),
        7 => (w - 1 - y, h - 1 - x),
        8 => (w - 1 - y, x),
        _ => (x, y),
    }
}

/// The plain pixels of `image` as orientation `o` shows them.
pub(crate) fn turn(image: &Image, o: u8) -> Vec<u8> {
    let mut out = vec![0; image.data.len()];
    turn_into(image, o, &mut out);
    out
}

fn turn_into(image: &Image, o: u8, out: &mut [u8]) {
    let mut at = 0;
    for v in image.views() {
        let slice = v.slice_bytes();
        for z in v.data.chunks_exact(slice) {
            let to = &mut out[at..at + slice];
            let (w, h) = (v.width as usize, v.height as usize);
            match v.format.unit_bytes() {
                1 => turn_slice::<1>(z, to, o, w, h),
                2 => turn_slice::<2>(z, to, o, w, h),
                3 => turn_slice::<3>(z, to, o, w, h),
                4 => turn_slice::<4>(z, to, o, w, h),
                6 => turn_slice::<6>(z, to, o, w, h),
                8 => turn_slice::<8>(z, to, o, w, h),
                12 => turn_slice::<12>(z, to, o, w, h),
                _ => turn_slice::<16>(z, to, o, w, h),
            }
            at += slice;
        }
    }
}

fn turn_slice<const N: usize>(from: &[u8], to: &mut [u8], o: u8, w: usize, h: usize) {
    let (from, to) = (from.as_chunks::<N>().0, to.as_chunks_mut::<N>().0);
    let ow = if o > 4 { h } else { w };
    if o == 4 {
        for (row, src) in to.chunks_exact_mut(w).zip(from.chunks_exact(w).rev()) {
            row.copy_from_slice(src);
        }
        return;
    }
    // Where pixels are stored goes by equal steps, along a row shown and from one row to the next.
    let at = |x, y| {
        let (x, y) = stored_at(o, w.cast_signed(), h.cast_signed(), x, y);
        y * w.cast_signed() + x
    };
    let (start, across, down) = (at(0, 0), at(1, 0) - at(0, 0), at(0, 1) - at(0, 0));
    for (y, row) in to.chunks_exact_mut(ow).enumerate() {
        let mut at = start + down * y.cast_signed();
        for p in row {
            *p = from[at.cast_unsigned()];
            at += across;
        }
    }
}

impl Image {
    /// Its pixels made those of `stored` turned, in the room it has.
    pub(crate) fn turn_from(&mut self, stored: &Self, o: u8) {
        turn_into(stored, o, &mut self.data);
    }

    /// The image turned or flipped as orientation `o` (1 to 8, numbered as EXIF does) says a stored picture is shown.
    /// Turned by its [`inverse`](inverse_orientation), it's back as it was.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](crate::ErrorKind::Unsupported) for blocks, which have to be [decompressed](Self::decompress)
    /// first, and [`Invalid`](crate::ErrorKind::Invalid) for a number that isn't an orientation.
    pub fn turned(mut self, o: u8) -> Result<Self> {
        ensure!((1..=8).contains(&o), Invalid, "there's no orientation {o}");
        ensure!(!self.info.format.is_block(), Unsupported, "blocks can't be turned");
        if o > 1 {
            self.data = turn(&self, o);
            if o > 4 {
                let s = self.info.shape;
                self.info.shape = Shape {
                    width: s.height,
                    height: s.width,
                    ..s
                };
            }
        }
        Ok(self)
    }
}

/// The orientation that undoes `o`: each undoes itself but the quarter turns, which undo each other.
#[must_use]
pub fn inverse_orientation(o: u8) -> u8 {
    match o {
        6 => 8,
        8 => 6,
        o => o,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Format;

    #[test]
    fn every_turn_is_undone_by_its_inverse() {
        let image = Image::flat(Format::RGB8, 3, 2, (0..18).collect()).unwrap();
        for o in 1..=8 {
            let turned = image.clone().turned(o).unwrap();
            assert_eq!((turned.width() == 2), o > 4);
            assert_eq!(turned.turned(inverse_orientation(o)).unwrap(), image, "{o}");
        }
        assert!(image.clone().turned(9).is_err());
        // Stored on its side: 6 is shown turned a quarter clockwise, so its first row is the first column, bottom up.
        let gray = Image::flat(Format::GRAY8, 3, 2, vec![1, 2, 3, 4, 5, 6]).unwrap();
        assert_eq!(gray.turned(6).unwrap().data(), [4, 1, 5, 2, 6, 3]);
    }

    #[test]
    fn exif_in_either_order() {
        let mut le = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        le.extend([0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0]);
        assert_eq!(of_exif(&le), 6);
        let mut be = b"MM\0*\0\0\0\x08\0\x01".to_vec();
        be.extend([1, 0x12, 0, 3, 0, 0, 0, 1, 0, 3, 0, 0]);
        assert_eq!(of_exif(&be), 3);
        be[19] = 9;
        assert_eq!(of_exif(&be), 1);
        assert_eq!(of_exif(b"II*\0\xff\xff\xff\xff"), 1);
    }
}
