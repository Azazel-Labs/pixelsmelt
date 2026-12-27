//! TGA: colors, gray and color maps, as they are or in runs.

use super::texture::{self, Stored};
use crate::bytes::{can_make, fill, flip, get, le16, le32, opaque_if_clear, size, some};
use crate::error::{Result, bail};
use crate::load::{Options, Pixels, Plan};
use crate::{Alpha, Info, Shape};

/// The end of a version 2 file.
const FOOTER: &[u8] = b"TRUEVISION-XFILE.\0";

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let head = get(b, 0, 18)?;
    let (mapped, kind) = (head[1] == 1, head[2]);
    let (first, count, map_bits) = (usize::from(le16(head, 3)?), usize::from(le16(head, 5)?), head[7]);
    let (w, h) = (le16(head, 12)?, le16(head, 14)?);
    let (depth, flags) = (head[16], head[17]);
    let has_alpha = flags & 0x0F != 0;
    // Sixteen bits have one of alpha, but only if the file says it's used.
    let color = |bits| {
        Ok(match bits {
            15 => texture::XRGB1555,
            16 if has_alpha => texture::ARGB1555,
            16 => texture::XRGB1555,
            24 => texture::BGR8,
            32 => texture::BGRA8,
            _ => bail!(Unsupported, "{bits}-bit colors aren't read"),
        })
    };
    let (stored, indexed) = match (kind & !8, depth) {
        (1, 8 | 16) if mapped => (color(map_bits)?, true),
        (2, _) => (color(depth)?, false),
        (3, 8) => (texture::R8, false),
        (3, 16) => (texture::LA8, false),
        (0, _) => bail!(Empty, "it has no pixels"),
        _ => bail!(Unsupported, "kind {kind} with {depth}-bit pixels isn't read"),
    };
    let format = stored.format();
    let runs = kind & 8 != 0;
    let mut name = if indexed {
        format!("{depth}-bit palette")
    } else {
        stored.name().into_owned()
    };
    if runs {
        name += ", runs";
    }
    let mut info = Info::new(format, Shape::flat(w.into(), h.into())).stored(name);
    // A version 2 file can say what its alpha is, in a part the footer has the place of.
    if b.ends_with(FOOTER)
        && let Ok(at @ 1..) = le32(b, b.len().saturating_sub(26))
        && b.get(size(at).saturating_add(494)) == Some(&4)
        && format.has_alpha()
    {
        info.alpha = Alpha::Premultiplied;
    }

    // What names the image, and a color map whether it's used or not, are before the pixels.
    let map_at = 18 + usize::from(head[0]);
    let entry = usize::from(map_bits.div_ceil(8));
    let map = some(b, map_at, if mapped { count * entry } else { 0 });
    let data = some(
        b,
        map_at.saturating_add(if mapped { count * entry } else { 0 }),
        usize::MAX,
    );
    Ok(Plan::new(info, move |_| {
        let n = usize::from(w) * usize::from(h);
        let bytes = usize::from(depth.div_ceil(8));
        let need = n * bytes;
        can_make(need, data.len(), if runs { 128 } else { 2 })?;
        let mut raw = if runs {
            unpack(data, bytes, need)
        } else {
            data[..data.len().min(need)].to_vec()
        };
        let short = raw.len();
        let whole = fill(&mut raw, need)?;
        let mut out = Vec::with_capacity(n * format.unit_bytes());
        if indexed {
            let mut colors = Vec::new();
            stored.read(&map[..map.len() / entry * entry], &mut colors);
            let size = format.unit_bytes();
            let missing = if size == 4 { &[0, 0, 0, 255][..] } else { &[0, 0, 0] };
            for p in raw.chunks_exact(bytes) {
                let i = p.iter().rev().fold(0, |i, &b| i << 8 | usize::from(b));
                let at = i.checked_sub(first).map(|i| i * size);
                out.extend_from_slice(at.and_then(|at| colors.get(at..at + size)).unwrap_or(missing));
            }
            // What was never there isn't the first color.
            out[short / bytes * size..].fill(0);
        } else if let Stored::As(_) = stored {
            out = raw;
        } else {
            stored.read(&raw, &mut out);
            out[short / bytes * format.unit_bytes()..].fill(0);
        }
        let row = usize::from(w) * format.unit_bytes();
        if format.has_alpha() {
            opaque_if_clear(&mut out, format.unit_bytes());
        }
        if flags & 0x20 == 0 {
            flip(&mut out, row);
        }
        if flags & 0x10 != 0 {
            // Pixels from the right.
            out.chunks_exact_mut(row).for_each(|r| flip(r, format.unit_bytes()));
        }
        Ok(Pixels { data: out, whole })
    }))
}

/// Runs of pixels of `size` bytes, toward `need` bytes in all. They may go on from one row to the next.
fn unpack(data: &[u8], size: usize, need: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(need);
    let mut rest = data;
    while out.len() < need {
        let Some(&head) = rest.split_off_first() else { break };
        let n = (usize::from(head & 0x7F) + 1).min((need - out.len()) / size);
        if head & 0x80 != 0 {
            let Some(p) = rest.split_off(..size) else { break };
            // The pixel, then what's there of the run again, until it's as long as it should be.
            let (at, end) = (out.len(), out.len() + n * size);
            out.extend_from_slice(&p[..size.min(end - at)]);
            while out.len() < end {
                out.extend_from_within(at..(end - out.len() + at).min(out.len()));
            }
        } else {
            let take = (n * size).min(rest.len());
            out.extend_from_slice(rest.split_off(..take).unwrap_or_default());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::{Format, Image};

    fn header(kind: u8, (w, h): (u16, u16), depth: u8, flags: u8, map: Option<(u16, u16, u8)>) -> Vec<u8> {
        let mut b = vec![0u8; 18];
        b[2] = kind;
        if let Some((first, len, bits)) = map {
            b[1] = 1;
            b[3..5].copy_from_slice(&first.to_le_bytes());
            b[5..7].copy_from_slice(&len.to_le_bytes());
            b[7] = bits;
        }
        b[12..14].copy_from_slice(&w.to_le_bytes());
        b[14..16].copy_from_slice(&h.to_le_bytes());
        (b[16], b[17]) = (depth, flags);
        b
    }

    fn read(b: &[u8]) -> Image {
        crate::read(b, "a.tga").unwrap()
    }

    #[test]
    fn colors() {
        // The bottom row first.
        let mut b = header(2, (2, 2), 24, 0, None);
        b.extend([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(read(&b).data(), [255, 0, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0]);
        assert!(crate::read(&b, "a.bin").is_err());
        // From the top and the right: a run of three, and one as it is.
        let mut b = header(10, (2, 2), 32, 0x38, None);
        b.extend([0x82, 10, 20, 30, 128, 0x00, 1, 2, 3, 4]);
        assert_eq!(
            read(&b).data(),
            [30, 20, 10, 128, 30, 20, 10, 128, 3, 2, 1, 4, 30, 20, 10, 128]
        );
        let mut b = header(2, (1, 1), 32, 0x20, None);
        b.extend([1, 2, 3, 0]);
        assert_eq!(read(&b).data(), [3, 2, 1, 255]);
        // Sixteen bits, with alpha and without.
        let mut b = header(2, (2, 1), 16, 0x21, None);
        b.extend([0x00, 0xFC, 0x1F, 0x00]);
        assert_eq!(read(&b).data(), [255, 0, 0, 255, 0, 0, 255, 0]);
        b[17] = 0x20;
        assert_eq!(read(&b).data(), [255, 0, 0, 0, 0, 255]);
    }

    #[test]
    fn gray_and_color_maps() {
        let mut b = header(3, (1, 1), 16, 0x28, None);
        b.extend([90, 200]);
        assert_eq!(
            (read(&b).format(), read(&b).data()),
            (Format::GRAY_ALPHA8, &[90, 200][..])
        );
        // Colors from the fourth on, after a name; one that isn't there is black.
        let mut b = header(1, (3, 1), 8, 0x20, Some((4, 2, 24)));
        b[0] = 3;
        b.extend(b"abc\x00\x00\xC8\x00\x64\x00\x04\x05\x09");
        assert_eq!(read(&b).data(), [200, 0, 0, 0, 100, 0, 0, 0, 0]);
    }

    #[test]
    fn files_cut_short() {
        let mut b = header(2, (16000, 16000), 24, 0, None);
        b.extend([1; 64]);
        assert!(crate::read(&b, "a.tga").is_err());
        let mut b = header(2, (4, 4), 24, 0x20, None);
        b.extend([7; 3]);
        assert_eq!(read(&b).data()[..6], [7, 7, 7, 0, 0, 0]);
        assert!(!read(&b).is_whole());
    }
}
