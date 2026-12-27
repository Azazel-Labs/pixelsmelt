//! TIFF: strips or tiles, compressed with nothing, LZW, `PackBits` or Deflate, of gray, palette, RGB or CMYK, in 1 to
//! 32 bits. Each picture in the file is a page.

use flate2::{Decompress, FlushDecompress};

use super::lzw;
use crate::bytes::{be16, be32, can_make, get, le16, le32, packbits, scale8, size, some, to_native};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Alpha, Channels, Color, Error, Format, Info, Sample, Shape};

/// Numbers in the file's byte order.
#[derive(Clone, Copy)]
struct File<'a> {
    b: &'a [u8],
    big: bool,
}

impl<'a> File<'a> {
    fn u16(self, at: usize) -> Result<u16> {
        if self.big { be16(self.b, at) } else { le16(self.b, at) }
    }

    fn u32(self, at: usize) -> Result<u32> {
        if self.big { be32(self.b, at) } else { le32(self.b, at) }
    }

    /// The bytes of a tag of the page at `page`, and the size of each value.
    fn raw(self, page: usize, tag: u16) -> Option<(&'a [u8], usize)> {
        let n = usize::from(self.u16(page).ok()?);
        let at = (0..n)
            .map(|i| page + 2 + i * 12)
            .find(|&at| self.u16(at).is_ok_and(|t| t == tag))?;
        let each = match self.u16(at + 2).ok()? {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 => 4,
            _ => return None,
        };
        let len = size(self.u32(at + 4).ok()?).checked_mul(each)?;
        // What fits is right there.
        let from = if len <= 4 { at + 8 } else { size(self.u32(at + 8).ok()?) };
        get(self.b, from, len).ok().map(|b| (b, each))
    }

    fn all(self, page: usize, tag: u16) -> Option<Vec<u32>> {
        let (b, each) = self.raw(page, tag)?;
        let file = File { b, ..self };
        let value = |i| match each {
            1 => Ok(u32::from(b[i])),
            2 => file.u16(i * 2).map(u32::from),
            _ => file.u32(i * 4),
        };
        (0..b.len() / each).map(value).collect::<Result<_>>().ok()
    }

    fn one(self, page: usize, tag: u16, usual: u32) -> u32 {
        self.raw(page, tag)
            .and_then(|(b, each)| {
                let file = File { b, ..self };
                match each {
                    1 => b.first().map(|&v| v.into()),
                    2 => file.u16(0).ok().map(Into::into),
                    _ => file.u32(0).ok(),
                }
            })
            .unwrap_or(usual)
    }
}

/// How the pixels are laid out.
struct Layout {
    /// Pixels across and down a strip or tile.
    cell: (usize, usize),
    offsets: Vec<u32>,
    sizes: Option<Vec<u32>>,
    compression: u32,
    predictor: u32,
    /// Whether each channel has strips or tiles of its own.
    apart: bool,
    /// Samples of a pixel, and bits of each.
    samples: usize,
    bits: usize,
}

pub(super) fn plan(b: &[u8], options: Options) -> Result<Plan<'_>> {
    let file = File {
        b,
        big: b.starts_with(b"MM"),
    };
    ensure!(
        b.starts_with(b"II") || file.big,
        Corrupt,
        "it doesn't start as a TIFF does"
    );
    ensure!(file.u16(2)? == 42, Unsupported, "it's a kind of TIFF that isn't read");
    // Each page says where the next is. One that goes back is a loop.
    let mut pages = vec![size(file.u32(4)?)];
    while let Some(&page) = pages.last() {
        let Ok(n) = file.u16(page) else { break };
        let Ok(next) = file.u32(page + 2 + usize::from(n) * 12) else {
            break;
        };
        if next == 0 || pages.len() > 0xFFFF || file.u16(size(next)).is_err() || pages.contains(&size(next)) {
            break;
        }
        pages.push(size(next));
    }
    let index = options.page(pages.len() as u32, 0)?;
    let page = pages[index as usize];
    file.u16(page)?;
    let one = |tag, usual| file.one(page, tag, usual);

    let shape = Shape::flat(one(256, 0), one(257, 0));
    ensure!(shape.width > 0 && shape.height > 0, Empty, "it has no pixels");
    let samples = one(277, 1) as usize;
    let bits = file.all(page, 258).unwrap_or_else(|| vec![1]);
    let kinds = file.all(page, 339).unwrap_or_else(|| vec![1]);
    ensure!(
        bits.iter().all(|b| *b == bits[0]) && kinds.iter().all(|k| *k == kinds[0]),
        Unsupported,
        "channels of different sizes aren't read"
    );
    let (bits, kind) = (bits.first().copied().unwrap_or(1), kinds.first().copied().unwrap_or(1));
    let sample = match (kind, bits) {
        (1 | 4, 1 | 2 | 4 | 8) => Sample::U8,
        (1 | 4, 16) => Sample::U16,
        (2, 8) => Sample::S8,
        (2, 16) => Sample::S16,
        (3, 16) => Sample::F16,
        (3, 32) => Sample::F32,
        _ => bail!(Unsupported, "{bits}-bit samples of kind {kind} aren't read"),
    };
    let meaning = one(262, if samples >= 3 { 2 } else { 1 });
    let (base, name) = match meaning {
        0 | 1 => (1, "gray"),
        2 => (3, "RGB"),
        3 => (1, "palette"),
        5 => (4, "CMYK"),
        6 => bail!(Unsupported, "YCbCr colors aren't read"),
        8..=10 => bail!(Unsupported, "Lab colors aren't read"),
        n => bail!(Unsupported, "colors of kind {n} aren't read"),
    };
    ensure!(
        (base..=16).contains(&samples),
        Corrupt,
        "{samples} samples in a pixel of {name}"
    );
    ensure!(bits >= 8 || samples == 1, Unsupported, "{bits}-bit {name} isn't read");
    ensure!(
        meaning != 3 && meaning != 5 || sample == Sample::U8 || sample == Sample::U16 && meaning == 5,
        Unsupported,
        "{bits}-bit {name} isn't read"
    );
    // What the first sample past the colors is. Many writers of RGBA don't say, and mean straight alpha.
    let usual = if (base, samples) == (3, 4) { 2 } else { 0 };
    let extra = if samples > base { one(338, usual) } else { 0 };
    let alpha = matches!(extra, 1 | 2);
    let channels = match (base == 1 && meaning != 3, alpha) {
        (true, false) => Channels::Gray,
        (true, true) => Channels::GrayAlpha,
        (false, false) => Channels::Rgb,
        (false, true) => Channels::Rgba,
    };
    let format = Format::Plain(channels, sample);
    let compression = one(259, 1);
    let how = match compression {
        1 => "",
        5 => ", LZW",
        8 | 32946 => ", Deflate",
        32773 => ", PackBits",
        2..=4 => bail!(Unsupported, "fax compression isn't read"),
        6 | 7 => bail!(Unsupported, "JPEG compression isn't read"),
        n => bail!(Unsupported, "compression {n} isn't read"),
    };
    let depth = if sample.is_float() {
        format!("{bits}-bit float")
    } else {
        format!("{bits}-bit")
    };
    let mut info = Info::new(format, shape).stored(format!("{depth} {name}{how}"));
    if extra == 1 {
        info.alpha = Alpha::Premultiplied;
    }
    (info.pages, info.page) = (pages.len() as u32, index);
    info.orientation = u8::try_from(one(274, 1))
        .ok()
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1);
    if let Some((icc, 1)) = file.raw(page, 34675)
        && meaning != 5
    {
        info.color = Color {
            icc: Some(icc.to_vec()),
            ..info.color
        }
        .declared();
    }

    let (w, h) = (shape.width as usize, shape.height as usize);
    let tiled = file.raw(page, 322).is_some();
    let layout = Layout {
        cell: if tiled {
            (one(322, 0) as usize, one(323, 0) as usize)
        } else {
            (w, size(one(278, shape.height)).min(h))
        },
        offsets: file.all(page, if tiled { 324 } else { 273 }).ok_or_else(Error::short)?,
        sizes: file.all(page, if tiled { 325 } else { 279 }),
        compression,
        predictor: one(317, 1),
        apart: one(284, 1) == 2 && samples > 1,
        samples,
        bits: bits as usize,
    };
    let (cw, ch) = layout.cell;
    ensure!(
        cw > 0 && ch > 0 && cw <= w.max(1 << 14) && ch <= h.max(1 << 14),
        Corrupt,
        "pieces of {cw} by {ch}"
    );
    ensure!(
        layout.predictor == 1 || layout.predictor == 2 && bits >= 8 || layout.predictor == 3 && sample.is_float(),
        Unsupported,
        "predictor {} isn't read",
        layout.predictor
    );
    let map = if meaning == 3 {
        file.all(page, 320).unwrap_or_default()
    } else {
        Vec::new()
    };
    let max = options.max_bytes;
    Ok(Plan::new(info, move |_| {
        // All of a pixel's samples, some of which may not be shown.
        let need = w as u64 * h as u64 * (samples * sample.bytes()) as u64;
        ensure!(need <= max, LimitExceeded, "{need} bytes are over the limit of {max}");
        let (raw, whole) = gather(file, &layout, w, h, sample.bytes())?;
        let plain = matches!(meaning, 1 | 2) && samples == channels.count() && bits >= 8;
        let data = if plain {
            raw
        } else {
            color(&raw, &layout, meaning, base, channels, sample, &map)
        };
        Ok(Pixels { data, whole })
    }))
}

/// Every sample, pixel by pixel, in the machine's byte order; those of less than a byte have one each.
fn gather(file: File<'_>, l: &Layout, w: usize, h: usize, bytes: usize) -> Result<(Vec<u8>, bool)> {
    let (cw, ch) = l.cell;
    let (across, down) = (w.div_ceil(cw), h.div_ceil(ch));
    let (planes, each) = if l.apart { (l.samples, 1) } else { (1, l.samples) };
    let row = (cw * each * l.bits).div_ceil(8);
    let cell = row * ch;
    // Of LZW, which makes the most. Each byte of samples smaller than one makes several.
    let spread = 8 / l.bits.min(8);
    let packed = cell.max(row.saturating_mul(h) * planes);
    can_make(packed.saturating_mul(spread), file.b.len(), 4096 * spread)?;
    let pixel = l.samples * bytes;
    let mut out = vec![0; w * h * pixel];
    let mut piece = Vec::new();
    let mut words = Box::new([(0, 0); 4096]);
    let mut made = 0;
    let mut whole = true;
    for i in 0..across * down * planes {
        let (plane, i) = (i / (across * down), i % (across * down));
        let (x, y) = (i % across * cw, i / across * ch);
        let rows = ch.min(h - y);
        let index = plane * across * down + i;
        let Some(&at) = l.offsets.get(index) else {
            whole = false;
            break;
        };
        let len = l
            .sizes
            .as_ref()
            .and_then(|s| s.get(index))
            .map_or(usize::MAX, |&n| size(n));
        let src = some(file.b, size(at), len);
        piece.clear();
        match l.compression {
            5 => {
                // Old writers had the codes the other way round.
                let n = if src.len() > 1 && src[0] == 0 && src[1] & 1 != 0 {
                    lzw::unpack::<false>(src, 8, row * rows, &mut words, &mut piece)
                } else {
                    lzw::unpack::<true>(src, 8, row * rows, &mut words, &mut piece)
                };
                piece.truncate(n);
            }
            8 | 32946 => {
                piece.resize((row * rows).min(src.len().saturating_mul(1032)), 0);
                let mut zlib = Decompress::new(true);
                let _ = zlib.decompress(src, &mut piece, FlushDecompress::Finish);
                piece.truncate(size(zlib.total_out()));
            }
            32773 => packbits(src, &mut piece, row * rows),
            _ => piece.extend_from_slice(&src[..src.len().min(row * rows)]),
        }
        made += piece.len();
        whole &= piece.len() >= row * rows;
        piece.resize(row * rows, 0);
        for (r, line) in piece.chunks_exact_mut(row).enumerate() {
            match l.predictor {
                2 => undo(line, each, bytes, file.big),
                3 => undo_float(line, each, bytes),
                _ => to_native(line, bytes, file.big),
            }
            let n = cw.min(w - x);
            let to = &mut out[((y + r) * w + x) * pixel..][..n * pixel];
            if l.bits < 8 {
                let mut to = to.iter_mut();
                super::numbers(line, l.bits as u32, n, |v| {
                    if let Some(o) = to.next() {
                        *o = v;
                    }
                });
            } else if l.apart {
                for (o, v) in to.chunks_exact_mut(pixel).zip(line.chunks_exact(bytes)) {
                    o[plane * bytes..][..bytes].copy_from_slice(v);
                }
            } else {
                to.copy_from_slice(&line[..n * pixel]);
            }
        }
    }
    ensure!(made > 0, Truncated, "the file is cut short");
    Ok((out, whole))
}

/// Each sample was the difference from the one before it in the same channel. It leaves them in the machine's order.
fn undo(line: &mut [u8], each: usize, bytes: usize, big: bool) {
    to_native(line, bytes, big);
    macro_rules! add {
        ($t:ty) => {{
            let v = line.as_chunks_mut::<{ size_of::<$t>() }>().0;
            for i in each..v.len() {
                v[i] = <$t>::from_ne_bytes(v[i])
                    .wrapping_add(<$t>::from_ne_bytes(v[i - each]))
                    .to_ne_bytes();
            }
        }};
    }
    match bytes {
        1 => add!(u8),
        2 => add!(u16),
        _ => add!(u32),
    }
}

/// Floats kept as all their highest bytes, then all the next, each the difference from the one before.
fn undo_float(line: &mut [u8], each: usize, bytes: usize) {
    for i in each..line.len() {
        line[i] = line[i].wrapping_add(line[i - each]);
    }
    let from = line.to_vec();
    let n = line.len() / bytes;
    for (i, o) in line.chunks_exact_mut(bytes).enumerate() {
        for (k, o) in o.iter_mut().enumerate() {
            *o = from[k * n + i];
        }
    }
    to_native(line, bytes, true);
}

/// Samples made into the channels they mean.
fn color(raw: &[u8], l: &Layout, meaning: u32, base: usize, to: Channels, sample: Sample, map: &[u32]) -> Vec<u8> {
    let n = sample.bytes();
    let mut out = Vec::with_capacity(raw.len() / l.samples * to.count());
    let entries = 1usize << l.bits.min(8);
    // Some writers' colors only go up to 255.
    let shift = if map.iter().any(|&v| v > 255) { 8 } else { 0 };
    for p in raw.chunks_exact(l.samples * n) {
        match meaning {
            0 | 1 => {
                // White is zero, or it isn't.
                let at = out.len();
                if l.bits < 8 {
                    out.push(scale8(p[0].into(), l.bits as u32));
                } else {
                    out.extend_from_slice(&p[..n]);
                }
                if meaning == 0 && matches!(sample, Sample::U8 | Sample::U16) {
                    out[at..].iter_mut().for_each(|v| *v = !*v);
                }
            }
            3 => {
                let i = usize::from(p[0]);
                out.extend((0..3).map(|c| map.get(c * entries + i).map_or(0, |v| (v >> shift) as u8)));
            }
            5 => {
                for c in 0..3 {
                    if n == 2 {
                        let v = |i: usize| 65535 - u64::from(u16::from_ne_bytes([p[i * 2], p[i * 2 + 1]]));
                        out.extend((((v(c) * v(3) + 32767) / 65535) as u16).to_ne_bytes());
                    } else {
                        let v = |i: usize| 255 - u32::from(p[i]);
                        out.push(((v(c) * v(3) + 127) / 255) as u8);
                    }
                }
            }
            _ => out.extend_from_slice(&p[..base * n]),
        }
        if to.has_alpha() {
            out.extend_from_slice(&p[base * n..][..n]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Image, Loader};

    type Tags = Vec<(u16, u16, Vec<u32>)>;

    /// A TIFF of pages, each tags with their type (3 for 16 bits, 4 for 32) and strips. Tiled when a tag says so.
    fn tiff(big: bool, pages: &[(Tags, Vec<Vec<u8>>)]) -> Vec<u8> {
        let two = |v: u16| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let four = |v: u32| if big { v.to_be_bytes() } else { v.to_le_bytes() };
        let mut b = if big { b"MM\0*".to_vec() } else { b"II*\0".to_vec() };
        let mut link = b.len();
        b.extend([0; 4]);
        for (tags, strips) in pages {
            let mut tags = tags.clone();
            let mut offsets = Vec::new();
            for s in strips {
                offsets.push(b.len() as u32);
                b.extend(s);
            }
            let tiled = u16::from(tags.iter().any(|t| t.0 == 322)) * 51;
            tags.push((273 + tiled, 4, offsets));
            tags.push((
                279 + 46 * u16::from(tiled > 0),
                4,
                strips.iter().map(|s| s.len() as u32).collect(),
            ));
            tags.sort_by_key(|t| t.0);
            let mut entries = two(tags.len() as u16).to_vec();
            for (tag, kind, values) in &tags {
                entries.extend(two(*tag));
                entries.extend(two(*kind));
                entries.extend(four(values.len() as u32));
                let mut bytes = Vec::new();
                for &v in values {
                    if *kind == 3 {
                        bytes.extend(two(v as u16));
                    } else {
                        bytes.extend(four(v));
                    }
                }
                if bytes.len() > 4 {
                    entries.extend(four(b.len() as u32));
                    b.extend(bytes);
                } else {
                    bytes.resize(4, 0);
                    entries.extend(bytes);
                }
            }
            let at = b.len() as u32;
            b[link..link + 4].copy_from_slice(&four(at));
            b.extend(entries);
            link = b.len();
            b.extend([0; 4]);
        }
        b
    }

    fn tags(w: u32, h: u32, bits: &[u32], meaning: u32, compression: u32) -> Tags {
        vec![
            (256, 4, vec![w]),
            (257, 4, vec![h]),
            (258, 3, bits.to_vec()),
            (259, 3, vec![compression]),
            (262, 3, vec![meaning]),
            (277, 3, vec![bits.len() as u32]),
        ]
    }

    fn read(b: &[u8]) -> Image {
        crate::read(b, "").unwrap()
    }

    #[test]
    fn every_compression() {
        let px: Vec<u8> = (0..36).map(|i| i * 7).collect();
        let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut zlib, &px).unwrap();
        let pack: Vec<u8> = [&[35][..], &px].concat();
        for (how, data) in [
            (1, px.clone()),
            (5, lzw::tests::pack::<true>(&px, 8, true)),
            (5, lzw::tests::pack::<false>(&px, 8, true)),
            (8, zlib.finish().unwrap()),
            (32773, pack),
        ] {
            for big in [false, true] {
                let image = read(&tiff(big, &[(tags(4, 3, &[8, 8, 8], 2, how), vec![data.clone()])]));
                assert!(image.is_whole() && image.data() == px, "{how} {big}");
            }
        }
        // Two strips, the second cut short.
        let mut t = tags(4, 3, &[8, 8, 8], 2, 1);
        t.push((278, 3, vec![2]));
        let image = read(&tiff(false, &[(t, vec![px[..24].to_vec(), px[24..30].to_vec()])]));
        assert!(!image.is_whole());
        assert_eq!(image.data(), [&px[..30], &[0; 6]].concat());
    }

    #[test]
    fn gray_palettes_and_ink() {
        let image = read(&tiff(
            false,
            &[(tags(10, 1, &[1], 0, 1), vec![vec![0b1000_0000, 0b0100_0000]])],
        ));
        assert_eq!(image.data(), [0, 255, 255, 255, 255, 255, 255, 255, 255, 0]);
        let mut map = vec![0; 48];
        (map[1], map[18], map[35]) = (0xFFFF, 0x8000, 0x4000);
        let mut t = tags(3, 1, &[4], 3, 1);
        t.push((320, 3, map));
        assert_eq!(
            read(&tiff(true, &[(t, vec![vec![0x12, 0x30]])])).data(),
            [255, 0, 0, 0, 128, 0, 0, 0, 64]
        );
        // Sixteen bits, each the difference from the last.
        for big in [false, true] {
            let mut t = tags(2, 1, &[16], 1, 1);
            t.push((317, 3, vec![2]));
            let data = if big { [0x40, 0, 0x20, 1] } else { [0, 0x40, 1, 0x20] };
            let image = read(&tiff(big, &[(t, vec![data.to_vec()])]));
            assert_eq!(
                image.data(),
                [0x4000u16.to_ne_bytes(), 0x6001u16.to_ne_bytes()].concat()
            );
        }
        assert_eq!(
            read(&tiff(false, &[(tags(1, 1, &[8; 4], 5, 1), vec![vec![255, 0, 0, 0]])])).data(),
            [0, 255, 255]
        );
    }

    #[test]
    fn floats_alpha_and_planes() {
        let v = [1.5f32, -2.0];
        let mut t = tags(2, 1, &[32], 1, 1);
        t.push((339, 3, vec![3]));
        let data = v.iter().flat_map(|v| v.to_le_bytes()).collect();
        let want: Vec<u8> = v.iter().flat_map(|v| v.to_ne_bytes()).collect();
        assert_eq!(read(&tiff(false, &[(t.clone(), vec![data])])).data(), want);
        // Their bytes apart, and differences.
        t.push((317, 3, vec![3]));
        let (a, b) = (v[0].to_be_bytes(), v[1].to_be_bytes());
        let mut data: Vec<u8> = a.iter().zip(b).flat_map(|(&a, b)| [a, b]).collect();
        for i in (1..8).rev() {
            data[i] = data[i].wrapping_sub(data[i - 1]);
        }
        assert_eq!(read(&tiff(false, &[(t, vec![data])])).data(), want);

        let mut t = tags(1, 1, &[8; 4], 2, 1);
        t.push((338, 3, vec![1]));
        let image = read(&tiff(false, &[(t, vec![vec![50, 100, 0, 128]])]));
        assert_eq!(
            (image.info().alpha, image.data()),
            (Alpha::Premultiplied, &[50, 100, 0, 128][..])
        );
        // A fourth sample that's said to mean nothing, and one that nothing is said of.
        let mut t = tags(1, 1, &[8; 4], 2, 1);
        t.push((338, 3, vec![0]));
        let image = read(&tiff(false, &[(t, vec![vec![50, 100, 0, 128]])]));
        assert_eq!((image.format(), image.data()), (Format::RGB8, &[50, 100, 0][..]));
        let image = read(&tiff(
            false,
            &[(tags(1, 1, &[8; 4], 2, 1), vec![vec![50, 100, 0, 128]])],
        ));
        assert_eq!(
            (image.info().alpha, image.data()),
            (Alpha::Straight, &[50, 100, 0, 128][..])
        );
        let mut t = tags(2, 1, &[8; 3], 2, 1);
        t.push((284, 3, vec![2]));
        assert_eq!(
            read(&tiff(false, &[(t, vec![vec![1, 2], vec![3, 4], vec![5, 6]])])).data(),
            [1, 3, 5, 2, 4, 6]
        );
    }

    #[test]
    fn tiles_pages_and_turns() {
        // 3 by 3 in tiles of 2 by 2, which go past its edges.
        let mut t = tags(3, 3, &[8], 1, 1);
        t.extend([(322, 3, vec![2]), (323, 3, vec![2])]);
        let tiles = vec![vec![1, 2, 4, 5], vec![3, 0, 6, 0], vec![7, 8, 0, 0], vec![9, 0, 0, 0]];
        // The second page is on its side.
        let mut side = tags(2, 1, &[8], 1, 1);
        side.push((274, 3, vec![6]));
        let file = tiff(true, &[(t, tiles), (side, vec![vec![1, 2]])]);
        let image = read(&file);
        assert_eq!(
            (image.info().pages, image.data()),
            (2, &[1, 2, 3, 4, 5, 6, 7, 8, 9][..])
        );
        let image = Loader::new().page(1).read(&file, "").unwrap();
        assert_eq!((image.width(), image.height(), image.info().page), (1, 2, 1));
        assert!(Loader::new().page(2).read(&file, "").is_err());
    }

    #[test]
    fn what_is_not_read_says_so() {
        let e = crate::read(&tiff(false, &[(tags(2, 2, &[8; 3], 2, 7), vec![vec![0; 12]])]), "").unwrap_err();
        assert_eq!(e.to_string(), "TIFF: JPEG compression isn't read");
        assert!(
            crate::read(
                &tiff(false, &[(tags(16000, 16000, &[8; 3], 2, 1), vec![vec![0; 100]])]),
                ""
            )
            .is_err()
        );
        // At 8 pixels a byte this packs into 4 MB, but what comes out doesn't.
        let packed = tiff(false, &[(tags(16000, 2000, &[1], 0, 1), vec![vec![0; 100]])]);
        assert!(crate::read(&packed, "").is_err());
    }
}
