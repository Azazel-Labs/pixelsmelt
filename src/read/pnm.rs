//! Netpbm's formats (PBM, PGM, PPM and PAM), and PFM, their float cousin.

use super::numbers;
use crate::bytes::{can_make, fill, flip, scale8, scale16, size, to_native};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Channels, Error, Format, Info, Sample, Shape};

/// How the numbers are written.
#[derive(Clone, Copy)]
enum Coded {
    /// As text.
    Text,
    /// A bit each, 1 for black.
    Bits,
    /// Bytes, or pairs of them.
    Bytes,
    /// Floats, the bottom row first.
    Floats { big: bool },
}

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(
        b.len() > 2 && b[0] == b'P',
        Corrupt,
        "it doesn't start as a Netpbm file does"
    );
    let mut r = Text(&b[2..]);
    let (channels, coded, w, h, max);
    match b[1] {
        kind @ b'1'..=b'6' => {
            (w, h) = (r.number()?, r.number()?);
            channels = if matches!(kind, b'3' | b'6') {
                Channels::Rgb
            } else {
                Channels::Gray
            };
            coded = match kind {
                b'1'..=b'3' => Coded::Text,
                b'4' => Coded::Bits,
                _ => Coded::Bytes,
            };
            max = if matches!(kind, b'1' | b'4') { 1 } else { r.number()? };
        }
        b'7' => {
            let (mut n, mut size, mut most) = (0, (0, 0), 0);
            let mut alpha = false;
            loop {
                match r.word()? {
                    b"ENDHDR" => break,
                    b"WIDTH" => size.0 = r.number()?,
                    b"HEIGHT" => size.1 = r.number()?,
                    b"DEPTH" => n = r.number()?,
                    b"MAXVAL" => most = r.number()?,
                    b"TUPLTYPE" => alpha |= r.word()?.ends_with(b"_ALPHA"),
                    _ => {}
                }
            }
            channels = match n {
                1 => Channels::Gray,
                2 if alpha => Channels::GrayAlpha,
                2 => Channels::Rg,
                3 => Channels::Rgb,
                4 => Channels::Rgba,
                _ => bail!(Unsupported, "{n} channels aren't read"),
            };
            ((w, h), max, coded) = (size, most, Coded::Bytes);
        }
        kind @ (b'F' | b'f') => {
            (w, h, max) = (r.number()?, r.number()?, 1);
            channels = if kind == b'F' { Channels::Rgb } else { Channels::Gray };
            let scale: Option<f32> = str::from_utf8(r.word()?).ok().and_then(|s| s.parse().ok());
            let Some(scale) = scale else {
                bail!(Corrupt, "no telling which way round its numbers are")
            };
            coded = Coded::Floats { big: scale > 0.0 };
        }
        _ => bail!(Corrupt, "it doesn't start as a Netpbm file does"),
    }
    ensure!((1..=65535).contains(&max), Corrupt, "a largest value of {max}");
    // One space, and only one, before anything but text.
    let data = r.0.get(1..).unwrap_or_default();
    let sample = match coded {
        Coded::Floats { .. } => Sample::F32,
        _ if max > 255 => Sample::U16,
        _ => Sample::U8,
    };
    let format = Format::Plain(channels, sample);
    let mut info = Info::new(format, Shape::flat(w, h));
    if max == 1 && sample == Sample::U8 {
        info.stored = "1-bit gray".into();
    } else if !matches!(max, 1 | 255 | 65535) {
        info.stored = format!("{} up to {max}", info.stored).into();
    }
    Ok(Plan::new(info, move |want| {
        let need = size(want.bytes(format));
        let row = size(format.row_bytes(w));
        match coded {
            Coded::Bits => {
                let across = (w as usize).div_ceil(8);
                can_make(need, data.len(), 16)?;
                let mut out = Vec::with_capacity(need);
                for r in data.chunks_exact(across).take(h as usize) {
                    numbers(r, 1, w as usize, |v| out.push((1 - v) * 255));
                }
                let whole = fill(&mut out, need)?;
                Ok(Pixels { data: out, whole })
            }
            Coded::Text => {
                can_make(need, data.len(), 2)?;
                let mut out = Vec::with_capacity(need);
                let mut r = Text(data);
                while out.len() < need {
                    // Black and white need no spaces between them.
                    let v = if b[1] == b'1' {
                        r.digit().map(|v| 1 - v.min(1))
                    } else {
                        r.number()
                    };
                    let Ok(v) = v else { break };
                    scaled(v.min(max), max, sample, &mut out);
                }
                let whole = fill(&mut out, need)?;
                Ok(Pixels { data: out, whole })
            }
            Coded::Bytes => {
                let mut pixels = super::raw(data, 0, need)?;
                if sample == Sample::U16 {
                    to_native(&mut pixels.data, 2, true);
                }
                if !matches!(max, 255 | 65535) {
                    let raw = std::mem::take(&mut pixels.data);
                    pixels.data.reserve(need);
                    let mut put = |v: u32| scaled(v.min(max), max, sample, &mut pixels.data);
                    if sample == Sample::U16 {
                        raw.as_chunks()
                            .0
                            .iter()
                            .for_each(|&v| put(u16::from_ne_bytes(v).into()));
                    } else {
                        raw.into_iter().for_each(|v| put(v.into()));
                    }
                }
                Ok(pixels)
            }
            Coded::Floats { big } => {
                let mut pixels = super::raw(data, 0, need)?;
                to_native(&mut pixels.data, 4, big);
                flip(&mut pixels.data, row);
                Ok(pixels)
            }
        }
    }))
}

/// `v` out of `max`, as a whole sample.
fn scaled(v: u32, max: u32, sample: Sample, out: &mut Vec<u8>) {
    // Most are a whole number of bits.
    let bits = (max + 1).is_power_of_two().then(|| max.count_ones());
    if sample == Sample::U16 {
        let v = bits.map_or_else(|| ((v * 65535 + max / 2) / max) as u16, |n| scale16(v, n));
        out.extend(v.to_ne_bytes());
    } else {
        out.push(bits.map_or_else(|| ((v * 255 + max / 2) / max) as u8, |n| scale8(v, n)));
    }
}

/// The text of a header: words with spaces between, and comments from `#` to the end of the line.
struct Text<'a>(&'a [u8]);

impl<'a> Text<'a> {
    fn skip(&mut self) {
        while let Some(&c) = self.0.first() {
            if c == b'#' {
                let end = self.0.iter().position(|&c| c == b'\n').unwrap_or(self.0.len());
                self.0 = &self.0[end..];
            } else if c.is_ascii_whitespace() {
                self.0 = &self.0[1..];
            } else {
                return;
            }
        }
    }

    fn word(&mut self) -> Result<&'a [u8]> {
        self.skip();
        let end = self
            .0
            .iter()
            .position(|c| c.is_ascii_whitespace() || *c == b'#')
            .unwrap_or(self.0.len());
        ensure!(end > 0, Truncated, "the file is cut short");
        Ok(self.0.split_off(..end).unwrap_or_default())
    }

    fn number(&mut self) -> Result<u32> {
        let word = self.word()?;
        str::from_utf8(word)
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::new(crate::ErrorKind::Corrupt, "a number that isn't one"))
    }

    fn digit(&mut self) -> Result<u32> {
        self.skip();
        match self.0.split_off_first() {
            Some(c @ b'0'..=b'9') => Ok(u32::from(c - b'0')),
            _ => Err(Error::short()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    fn read(b: &[u8]) -> Image {
        crate::read(b, "").unwrap()
    }

    #[test]
    fn text_bits_and_bytes() {
        assert_eq!(
            read(b"P1\n# a comment\n3 2\n10 1\n0 1 0").data(),
            [0, 255, 0, 255, 0, 255]
        );
        assert_eq!(read(b"P2 2 1 15 0 15").data(), [0, 255]);
        assert_eq!(read(b"P3 1 1 100\n50 100 0\n").data(), [128, 255, 0]);
        assert_eq!(
            read(b"P4 9 1\n\x80\x80").data(),
            [0, 255, 255, 255, 255, 255, 255, 255, 0]
        );
        assert_eq!(read(b"P6 1 1 255\n\x23\x0A\x03").data(), [0x23, 0x0A, 3]);
        let image = read(b"P5 1 2 65535 \x12\x34\xFF\xFF");
        assert_eq!(image.format(), Format::Plain(Channels::Gray, Sample::U16));
        assert_eq!(image.data(), [0x1234u16.to_ne_bytes(), [0xFF; 2]].concat());
        let pam = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n\x01\x02\x03\x04";
        assert_eq!(
            (read(pam).format(), read(pam).data()),
            (Format::RGBA8, &[1, 2, 3, 4][..])
        );
        assert!(!read(b"P5 4 4 255\n12345").is_whole());
        assert!(crate::read(b"P5 4 x 255\n12345", "").is_err());
    }

    #[test]
    fn floats_from_the_bottom() {
        let mut b = b"Pf\n1 2\n-1.0\n".to_vec();
        b.extend([1.5f32, -2.0].iter().flat_map(|v| v.to_le_bytes()));
        let image = read(&b);
        assert_eq!(
            image.data(),
            [-2.0f32, 1.5].iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<_>>()
        );
    }
}
