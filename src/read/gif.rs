//! GIF: every frame, drawn whole, as RGBA.
//!
//! It was written for Ruin, because it's faster than the crates there are; most of that is in `lzw.rs`.

use std::num::NonZeroU32;

use super::compose::{After, Canvas, Rect};
use super::delay;
use super::lzw::unpack;
use crate::bytes::{can_make, size};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Animation, Color, Error, Format, Info, Shape};

/// A frame as the file has it.
struct Frame<'a> {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    /// Its color table, or the one all frames share.
    colors: &'a [u8],
    clear: Option<u8>,
    laced: bool,
    after: After,
    /// Bits of a color number, and the sub-blocks of codes.
    bits: u32,
    data: &'a [u8],
}

struct File<'a> {
    width: usize,
    height: usize,
    colors: usize,
    frames: Vec<Frame<'a>>,
    delays: Vec<std::time::Duration>,
    plays: Option<NonZeroU32>,
    whole: bool,
}

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let file = read(b)?;
    let shape = Shape {
        frames: file.frames.len() as u32,
        ..Shape::flat(file.width as u32, file.height as u32)
    };
    let mut info = Info::new(Format::RGBA8, shape).stored(format!("{}-color palette", file.colors));
    info.color = Color::srgb().declared();
    if shape.frames > 1 {
        info.animation = Some(Animation {
            delays: file.delays.clone(),
            plays: file.plays,
            declared: true,
        });
    }
    Ok(Plan::new(info, move |want| pixels(&file, want, b.len())))
}

fn read(b: &[u8]) -> Result<File<'_>> {
    let mut r = Reader(b);
    ensure!(
        matches!(r.bytes(6)?, b"GIF87a" | b"GIF89a"),
        Corrupt,
        "it doesn't start as a GIF does"
    );
    let (mut width, mut height) = (r.u16()?, r.u16()?);
    let flags = r.u8()?;
    r.bytes(2)?;
    let shared = r.colors(flags)?;
    let mut file = File {
        width: 0,
        height: 0,
        colors: 0,
        frames: Vec::new(),
        delays: Vec::new(),
        plays: NonZeroU32::new(1),
        whole: true,
    };
    // What the file says of the next frame before the frame itself.
    let (mut clear, mut after, mut ms) = (None, After::Keep, 0);
    loop {
        let mut next = || -> Result<bool> {
            match r.u8()? {
                0x2C => {}
                0x21 => {
                    let kind = r.u8()?;
                    let mut first = true;
                    let mut looped = false;
                    r.blocks(|b| {
                        match (kind, b) {
                            (0xF9, &[flags, lo, hi, color]) => {
                                clear = (flags & 1 != 0).then_some(color);
                                after = match flags >> 2 & 7 {
                                    2 => After::Clear,
                                    3 => After::Restore,
                                    _ => After::Keep,
                                };
                                ms = u64::from(u16::from_le_bytes([lo, hi])) * 10;
                            }
                            (0xFF, b"NETSCAPE2.0" | b"ANIMEXTS1.0") if first => looped = true,
                            // Times it plays again after the first, or 0 for always.
                            (0xFF, &[1, lo, hi]) if looped => {
                                let n = u32::from(u16::from_le_bytes([lo, hi]));
                                file.plays = if n == 0 { None } else { NonZeroU32::new(n + 1) };
                            }
                            _ => {}
                        }
                        first = false;
                    })?;
                    return Ok(true);
                }
                0x3B => return Ok(false),
                // It can't be read past, so browsers take it for the end.
                _ => bail!(Corrupt, "neither a frame nor the end where one should be"),
            }
            let (left, top, w, h) = (r.u16()?, r.u16()?, r.u16()?, r.u16()?);
            let flags = r.u8()?;
            let Some(colors) = r.colors(flags)?.or(shared) else {
                bail!(Corrupt, "a frame with no colors");
            };
            let bits = u32::from(r.u8()?);
            let start = r.0;
            // A frame that's cut short is still a frame.
            let cut = r.blocks(|_| {}).is_err();
            if (width, height) == (0, 0) {
                (width, height) = (left + w, top + h);
            }
            file.colors = file.colors.max(colors.len() / 3);
            file.frames.push(Frame {
                left,
                top,
                width: w,
                height: h,
                colors,
                clear: clear.take(),
                laced: flags & 0x40 != 0,
                after: std::mem::replace(&mut after, After::Keep),
                bits,
                data: &start[..start.len() - r.0.len()],
            });
            file.delays.push(delay(std::mem::take(&mut ms)));
            if cut { Err(Error::short()) } else { Ok(true) }
        };
        match next() {
            Ok(true) => {}
            Ok(false) => break,
            // What came before still counts.
            Err(_) if !file.frames.is_empty() => {
                file.whole = false;
                break;
            }
            Err(e) => return Err(e),
        }
    }
    ensure!(!file.frames.is_empty(), Empty, "there are no frames");
    (file.width, file.height) = (width, height);
    Ok(file)
}

fn pixels(file: &File<'_>, want: &Shape, len: usize) -> Result<Pixels> {
    let (w, h) = (file.width, file.height);
    // A code of 9 bits or so makes 4096 pixels at most, of 4 bytes each.
    can_make(w * h * 4, len, 16384)?;
    let mut data = vec![0; size(want.bytes(Format::RGBA8))];
    let mut whole = file.whole || file.frames.len() > want.frames as usize;
    let mut canvas = Canvas::new(&mut data, w, h, 4);
    let mut words = Box::new([(0, 0); 4096]);
    let (mut codes, mut dots) = (Vec::new(), Vec::new());
    for f in file.frames.iter().take(want.frames as usize) {
        // The part of the frame that's on the canvas.
        let across = f.width.min(w.saturating_sub(f.left));
        let down = f.height.min(h.saturating_sub(f.top));
        let rect = Rect(f.left.min(w), f.top.min(h), across, down);
        let Some(out) = canvas.frame(rect, f.after) else { break };
        if f.width == 0 || f.height == 0 {
            continue;
        }
        codes.clear();
        let mut r = Reader(f.data);
        while let Ok(n) = r.u8()
            && n > 0
        {
            let n = usize::from(n).min(r.0.len());
            codes.extend_from_slice(r.bytes(n)?);
        }
        let need = f.width * f.height;
        let made = unpack::<false>(&codes, f.bits, need, &mut words, &mut dots);
        whole &= made == need;

        let mut colors = [[0, 0, 0, 255]; 256];
        for (c, t) in colors.iter_mut().zip(f.colors.as_chunks::<3>().0) {
            *c = [t[0], t[1], t[2], 255];
        }
        let mut rows = dots[..made].chunks(f.width);
        let mut put = |y: usize| {
            let Some(row) = rows.next() else { return };
            if y >= down {
                return;
            }
            let at = ((f.top + y) * w + f.left) * 4;
            let out = out[at..at + across * 4].as_chunks_mut::<4>().0;
            match f.clear {
                None => out.iter_mut().zip(row).for_each(|(o, &i)| *o = colors[usize::from(i)]),
                Some(clear) => {
                    for (o, &i) in out.iter_mut().zip(row) {
                        if i != clear {
                            *o = colors[usize::from(i)];
                        }
                    }
                }
            }
        };
        if across == 0 {
            continue;
        }
        if f.laced {
            // Every 8th row, those halfway between, and so on.
            [(0, 8), (4, 8), (2, 4), (1, 2)]
                .into_iter()
                .flat_map(|(from, by)| (from..f.height).step_by(by))
                .for_each(&mut put);
        } else {
            (0..f.height).for_each(&mut put);
        }
    }
    Ok(Pixels { data, whole })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        self.0.split_off(..n).ok_or_else(Error::short)
    }

    fn u8(&mut self) -> Result<u8> {
        self.0.split_off_first().copied().ok_or_else(Error::short)
    }

    fn u16(&mut self) -> Result<usize> {
        let b = self.bytes(2)?;
        Ok(usize::from(u16::from_le_bytes([b[0], b[1]])))
    }

    /// The color table a byte of flags says there is.
    fn colors(&mut self, flags: u8) -> Result<Option<&'a [u8]>> {
        if flags & 0x80 == 0 {
            return Ok(None);
        }
        self.bytes(3 << ((flags & 7) + 1)).map(Some)
    }

    /// Goes past a run of sub-blocks, each given to `each`.
    fn blocks(&mut self, mut each: impl FnMut(&'a [u8])) -> Result<()> {
        loop {
            let n = usize::from(self.u8()?);
            if n == 0 {
                return Ok(());
            }
            each(self.bytes(n)?);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use super::*;
    use crate::{ErrorKind, Image, Keep, Loader, Part};

    fn header(w: u16, h: u16) -> Vec<u8> {
        let mut out = b"GIF89a".to_vec();
        out.extend([w.to_le_bytes(), h.to_le_bytes()].concat());
        out.extend([0, 0, 0]);
        out
    }

    /// What comes before a frame: its clear color, what's done after it, and its delay.
    fn control(out: &mut Vec<u8>, clear: Option<u8>, after: u8, hundredths: u16) {
        out.extend([0x21, 0xF9, 4, after << 2 | u8::from(clear.is_some())]);
        out.extend(hundredths.to_le_bytes());
        out.extend([clear.unwrap_or(0), 0]);
    }

    /// A frame at (`x`, `y`) whose color `i` is (i, 255 - i, 7). `full` says what its writer does with a table of 4096
    /// words: begins another, or keeps to the words it has.
    fn frame(
        out: &mut Vec<u8>,
        (x, y, w, h): (u16, u16, u16, u16),
        bits: u8,
        dots: &[u8],
        (laced, full): (bool, bool),
    ) {
        out.push(0x2C);
        out.extend([x, y, w, h].into_iter().flat_map(u16::to_le_bytes));
        out.push(0x80 | (bits - 1) | if laced { 0x40 } else { 0 });
        out.extend((0..1u16 << bits).flat_map(|i| [i as u8, 255 - i as u8, 7]));
        let bits = bits.max(2);
        out.push(bits);
        let clear = 1usize << bits;
        let (mut packed, mut buf, mut n) = (Vec::new(), 0u32, 0);
        let mut put = |code: usize, width: u32| {
            buf |= (code as u32) << n;
            n += width;
            while n >= 8 {
                packed.push(buf as u8);
                buf >>= 8;
                n -= 8;
            }
        };
        let mut words = HashMap::new();
        let (mut next, mut width) = (clear + 2, u32::from(bits) + 1);
        put(clear, width);
        let mut word = usize::from(dots[0]);
        for &d in &dots[1..] {
            if let Some(&longer) = words.get(&(word, d)) {
                word = longer;
                continue;
            }
            put(word, width);
            if next == 1 << width && width < 12 {
                width += 1;
            }
            if next < 4096 {
                words.insert((word, d), next);
                next += 1;
            } else if full {
                put(clear, width);
                words.clear();
                (next, width) = (clear + 2, u32::from(bits) + 1);
            }
            word = usize::from(d);
        }
        put(word, width);
        if next == 1 << width && width < 12 {
            width += 1;
        }
        put(clear + 1, width);
        put(0, 7);
        for block in packed.chunks(255) {
            out.push(block.len() as u8);
            out.extend(block);
        }
        out.push(0);
    }

    fn read(b: &[u8]) -> Result<Image> {
        crate::read(b, "")
    }

    #[test]
    fn frames_of_every_kind_are_read() {
        let (w, h) = (211u16, 157u16);
        for bits in [1, 2, 4, 8] {
            for how in [(false, false), (false, true), (true, true)] {
                // Runs of one color with noise between them, so that words come both long and short.
                let mut seed = 0x9E37_79B9u32;
                let rows: Vec<Vec<u8>> = (0..h)
                    .map(|y| {
                        let dot = |x| {
                            seed ^= seed << 13;
                            seed ^= seed >> 17;
                            seed ^= seed << 5;
                            let even = (x / 40 + y / 30) % 2 == 0;
                            let v = if even { x / 9 } else { (seed >> 16) as u16 };
                            v as u8 & (0xFF >> (8 - bits))
                        };
                        (0..w).map(dot).collect()
                    })
                    .collect();
                let by = [(0, 8), (4, 8), (2, 4), (1, 2)];
                let order: Vec<usize> = if how.0 {
                    by.iter().flat_map(|&(from, by)| (from..h.into()).step_by(by)).collect()
                } else {
                    (0..h.into()).collect()
                };
                let dots: Vec<u8> = order.iter().flat_map(|&y| rows[y].clone()).collect();
                let mut file = header(w, h);
                frame(&mut file, (0, 0, w, h), bits, &dots, how);
                file.push(0x3B);
                let image = read(&file).unwrap();
                let want: Vec<u8> = rows.iter().flatten().flat_map(|&i| [i, 255 - i, 7, 255]).collect();
                assert_eq!((image.width(), image.height()), (w.into(), h.into()));
                assert!(image.is_whole() && image.data() == want, "{bits} bits, {how:?}");
                assert_eq!(image.info().stored, format!("{}-color palette", 1u16 << bits));
            }
        }
    }

    /// Three frames of 3 by 1: all of it, then the middle over that, put back after, then the right with a hole.
    fn three() -> Vec<u8> {
        let mut b = header(3, 1);
        b.extend(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\x02\x00\x00");
        control(&mut b, None, 1, 5);
        frame(&mut b, (0, 0, 3, 1), 2, &[1, 1, 1], (false, false));
        control(&mut b, None, 3, 0);
        frame(&mut b, (1, 0, 1, 1), 2, &[2], (false, false));
        control(&mut b, Some(0), 1, 300);
        frame(&mut b, (1, 0, 2, 1), 2, &[0, 3], (false, false));
        b.push(0x3B);
        b
    }

    fn reds(image: &Image, frame: u32) -> Vec<u8> {
        let v = image
            .view(Part {
                frame,
                ..Part::default()
            })
            .unwrap();
        v.data.iter().step_by(4).copied().collect()
    }

    #[test]
    fn frames_are_whole_pictures() {
        let image = read(&three()).unwrap();
        assert_eq!(image.shape().frames, 3);
        assert_eq!(
            [reds(&image, 0), reds(&image, 1), reds(&image, 2)],
            [[1, 1, 1], [1, 2, 1], [1, 1, 3]]
        );
        let a = image.info().animation.clone().unwrap();
        let ms = Duration::from_millis;
        assert_eq!(a.delays, [ms(50), ms(100), ms(3000)]);
        assert_eq!(a.plays.unwrap().get(), 3);
        let first = Loader::new().keep(Keep::FIRST).read(&three(), "").unwrap();
        assert_eq!(first.info().cut_from.map(|s| s.frames), Some(3));
        assert_eq!(first.shape(), Shape::flat(3, 1));
        assert!(first.is_whole() && first.info().animation.is_none());
        assert_eq!(first.data(), &image.data()[..12]);
    }

    #[test]
    fn a_file_cut_off_shows_what_it_has() {
        let file = three();
        let mut most = 0;
        for n in 0..file.len() - 1 {
            match read(&file[..n]) {
                Ok(image) => {
                    assert!(image.shape().frames >= most);
                    most = image.shape().frames;
                    if most == 3 {
                        assert_eq!(reds(&image, 1), [1, 2, 1]);
                    }
                }
                Err(e) => {
                    assert_eq!(most, 0);
                    let want = if n == 0 { ErrorKind::Empty } else { ErrorKind::Truncated };
                    assert!(n < 6 || e.kind() == want, "{n}: {e}");
                }
            }
        }
        assert_eq!(most, 3);
        // Without only the byte that ends it, a file is whole.
        assert!(read(&file[..file.len() - 1]).is_ok());
    }

    #[test]
    fn a_size_that_a_file_cannot_fill_is_refused() {
        let mut file = three();
        file[6..10].copy_from_slice(&[0xFF, 0x1F, 0xFF, 0x1F]);
        assert_eq!(read(&file).unwrap_err().kind(), ErrorKind::Truncated);
        file[6..10].fill(0xFF);
        assert_eq!(read(&file).unwrap_err().kind(), ErrorKind::LimitExceeded);
        // A frame far larger than the canvas and its codes.
        let mut file = three();
        let at = file.iter().position(|&b| b == 0x2C).unwrap() + 5;
        file[at..at + 4].fill(0xFF);
        assert!(!read(&file).unwrap().is_whole());
        // No size but its frame's.
        let mut file = three();
        file[6..10].fill(0);
        assert_eq!(read(&file).unwrap().width(), 3);
    }
}
