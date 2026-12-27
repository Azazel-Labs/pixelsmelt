//! PSD and PSB: the merged picture that Photoshop keeps for programs that don't read layers.

use crate::bytes::{be16, be32, can_make, fill, get, packbits, size, some, to_native};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Channels, Color, Format, Info, Sample, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(b"8BPS"), Corrupt, "it doesn't start as a PSD does");
    let large = match be16(b, 4)? {
        1 => false,
        2 => true,
        n => bail!(Unsupported, "version {n} isn't read"),
    };
    let channels = usize::from(be16(b, 12)?);
    let shape = Shape::flat(be32(b, 18)?, be32(b, 14)?);
    let (depth, mode) = (be16(b, 22)?, be16(b, 24)?);
    let (base, name) = match (mode, depth) {
        (0, 1) => (1, "1-bit"),
        (1 | 8, 8 | 16 | 32) => (1, "gray"),
        (2, 8) => (1, "palette"),
        (3, 8 | 16 | 32) => (3, "RGB"),
        (4, 8 | 16) => (4, "CMYK"),
        (5 | 6 | 7 | 9, _) => bail!(Unsupported, "Lab and multichannel colors aren't read"),
        _ => bail!(Corrupt, "{depth}-bit colors of mode {mode}"),
    };
    ensure!(channels >= base, Corrupt, "{channels} channels are too few");

    // What a palette is, resources, layers, then the merged picture.
    let mut at = 26;
    let mut section = |wide: bool| -> Result<(usize, usize)> {
        let (n, head) = if wide {
            ((u64::from(be32(b, at)?) << 32) | u64::from(be32(b, at + 4)?), 8)
        } else {
            (be32(b, at)?.into(), 4)
        };
        let start = at + head;
        at = start.saturating_add(size(n));
        Ok((start, size(n)))
    };
    let (palette, palette_len) = section(false)?;
    let (resources, resources_len) = section(false)?;
    let (layers, layers_len) = section(large)?;
    let palette = if mode == 2 && palette_len >= 768 {
        get(b, palette, 768)?
    } else {
        &[]
    };
    let compression = be16(b, at)?;
    ensure!(compression < 2, Unsupported, "a merged picture in a ZIP isn't read");
    let at = at + 2;

    let alpha = channels > base && mode != 0 && mode != 2;
    // Whether that's how clear the picture is, or only something else kept there.
    let clear = alpha && merged_alpha(some(b, layers, layers_len), large);
    let sample = match depth {
        16 => Sample::U16,
        32 => Sample::F32,
        _ => Sample::U8,
    };
    let kind = match (base == 1 && mode != 2, alpha) {
        (true, false) => Channels::Gray,
        (true, true) => Channels::GrayAlpha,
        (false, false) => Channels::Rgb,
        (false, true) => Channels::Rgba,
    };
    let format = Format::Plain(kind, sample);
    let mut info = Info::new(format, shape).stored(match depth {
        1 => "1-bit gray".to_owned(),
        _ => format!("{depth}-bit {name}"),
    });
    if let Some(icc) = resource(some(b, resources, resources_len), 1039) {
        // Of CMYK's own colors, which these no longer are.
        if mode != 4 {
            info.color = Color {
                icc: Some(icc.to_vec()),
                ..info.color
            }
            .declared();
        }
    }

    Ok(Plan::new(info, move |_| {
        let (w, h) = (shape.width as usize, shape.height as usize);
        let used = base + usize::from(alpha);
        let row = (w * usize::from(depth)).div_ceil(8);
        let need = row * h * used;
        // A byte of 1-bit gray makes 8 of what comes out.
        let spread = if depth == 1 { 8 } else { 1 };
        can_make(need * spread, b.len().saturating_sub(at), 128 * spread)?;
        let mut planes = Vec::with_capacity(need);
        let mut whole = true;
        if compression == 0 {
            planes.extend_from_slice(some(b, at, need));
        } else {
            // The length of every row of every channel, then the rows.
            let wide = if large { 4 } else { 2 };
            let mut from = at.saturating_add(channels * h * wide);
            for i in 0..used * h {
                let n = if large {
                    be32(b, at + i * 4)
                } else {
                    be16(b, at + i * 2).map(u32::from)
                };
                let Ok(n) = n else { break };
                let coded = some(b, from, size(n));
                if coded.len() < size(n) {
                    whole = false;
                }
                if coded.is_empty() {
                    break;
                }
                // Rows stay where they belong when one goes wrong.
                let end = (i + 1) * row;
                packbits(coded, &mut planes, end);
                whole &= planes.len() == end;
                planes.resize(end, 0);
                from = from.saturating_add(size(n));
            }
        }
        whole &= fill(&mut planes, need)?;
        to_native(&mut planes, sample.bytes(), true);
        let data = match sample {
            Sample::U8 if depth == 1 => {
                let mut out = Vec::with_capacity(w * h);
                for r in planes.chunks_exact(row) {
                    super::numbers(r, 1, w, |v| out.push((1 - v) * 255));
                }
                out
            }
            Sample::U8 if mode == 2 => {
                let of = |i: u8| [0, 256, 512].map(|at| palette.get(at + usize::from(i)).copied().unwrap_or(0));
                planes.iter().flat_map(|&i| of(i)).collect()
            }
            Sample::U8 => weave(&planes, 255, mode == 4, base, alpha, clear, |[v]| v, |v| [v]),
            Sample::U16 => weave(
                &planes,
                65535,
                mode == 4,
                base,
                alpha,
                clear,
                u16::from_ne_bytes,
                u16::to_ne_bytes,
            ),
            // Floats aren't blended over anything.
            _ => {
                let v = planes.as_chunks::<4>().0;
                let n = w * h;
                (0..n).flat_map(|i| (0..used).flat_map(move |c| v[c * n + i])).collect()
            }
        };
        Ok(Pixels { data, whole })
    }))
}

/// Planes made into pixels: ink made into light, and the white that a merged picture is on taken away again.
#[allow(clippy::too_many_arguments, reason = "one job that needs them all")]
fn weave<const N: usize, T: Copy + Into<u32> + TryFrom<u32> + Default>(
    planes: &[u8],
    max: u32,
    ink: bool,
    base: usize,
    alpha: bool,
    clear: bool,
    get: impl Fn([u8; N]) -> T,
    put: impl Fn(T) -> [u8; N],
) -> Vec<u8> {
    let v = planes.as_chunks::<N>().0;
    let n = v.len() / (base + usize::from(alpha));
    let colors = base.min(3);
    let mut out = Vec::with_capacity(n * (colors + usize::from(alpha)) * N);
    let max = u64::from(max);
    let at = |c: usize, i: usize| u64::from(get(v[c * n + i]).into());
    for i in 0..n {
        let a = if alpha { at(base, i) } else { max };
        for c in 0..colors {
            let mut v = at(c, i);
            if ink {
                // Kept the other way up: the most is no ink.
                v = (v * at(3, i) + max / 2) / max;
            }
            if clear && a > 0 && a < max {
                v = ((v * max).saturating_sub(max * (max - a)) + a / 2).min(max * a) / a;
            }
            out.extend_from_slice(&put(T::try_from(v as u32).unwrap_or_default()));
        }
        if alpha {
            out.extend_from_slice(&put(T::try_from(a as u32).unwrap_or_default()));
        }
    }
    out
}

/// Whether the layers say that the merged picture's first extra channel is how clear it is: by a count of layers below
/// zero, or for deep colors by a mark after them.
fn merged_alpha(b: &[u8], large: bool) -> bool {
    let wide = |b: &[u8], at: usize| -> Option<(usize, usize)> {
        if large {
            let (hi, lo) = (be32(b, at).ok()?, be32(b, at + 4).ok()?);
            Some((size(u64::from(hi) << 32 | u64::from(lo)), 8))
        } else {
            Some((size(be32(b, at).ok()?), 4))
        }
    };
    let Some((n, head)) = wide(b, 0) else { return false };
    if n >= 2 {
        return be16(b, head).is_ok_and(|n| n.cast_signed() < 0);
    }
    // Past the mask that all layers share.
    let mut at = head.saturating_add(n);
    let Ok(mask) = be32(b, at) else { return false };
    at = at.saturating_add(4).saturating_add(size(mask));
    while let Ok(block) = get(b, at, 8) {
        if !matches!(&block[..4], b"8BIM" | b"8B64") {
            return false;
        }
        if matches!(&block[4..], b"Mt16" | b"Mt32" | b"Mtrn") {
            return true;
        }
        let deep = matches!(
            &block[4..],
            b"LMsk" | b"Lr16" | b"Lr32" | b"Layr" | b"Alph" | b"FMsk" | b"lnk2" | b"FEid" | b"FXid" | b"PxSD"
        );
        let n = if large && deep {
            wide(b, at + 8)
        } else {
            be32(b, at + 8).ok().map(|n| (size(n), 4))
        };
        let Some((n, head)) = n else { return false };
        at = at.saturating_add(8 + head).saturating_add(n.saturating_add(3) & !3);
    }
    false
}

/// One of the resources, by its number.
fn resource(mut b: &[u8], id: u16) -> Option<&[u8]> {
    while b.starts_with(b"8BIM") {
        let number = be16(b, 4).ok()?;
        // A name, whose length and itself take an even number of bytes.
        let name = (usize::from(*b.get(6)?) + 1).next_multiple_of(2);
        let n = size(be32(b, 6 + name).ok()?);
        let start = 10 + name;
        if number == id {
            return get(b, start, n).ok();
        }
        b = b.get(start.saturating_add(n.saturating_add(1) & !1)..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Image;

    fn psd(
        (channels, w, h): (u16, u32, u32),
        (depth, mode): (u16, u16),
        palette: &[u8],
        layers: i16,
        compression: u16,
        data: &[u8],
    ) -> Vec<u8> {
        let mut b = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        b.extend(channels.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend(w.to_be_bytes());
        b.extend(depth.to_be_bytes());
        b.extend(mode.to_be_bytes());
        b.extend((palette.len() as u32).to_be_bytes());
        b.extend(palette);
        // A color profile of 3 bytes.
        b.extend(16u32.to_be_bytes());
        b.extend(b"8BIM\x04\x0F\0\0\0\0\0\x03icc\0");
        b.extend(6u32.to_be_bytes());
        b.extend(2u32.to_be_bytes());
        b.extend(layers.to_be_bytes());
        b.extend(compression.to_be_bytes());
        b.extend(data);
        b
    }

    fn read(b: &[u8]) -> Image {
        crate::read(b, "").unwrap()
    }

    #[test]
    fn colors_and_alpha() {
        let image = read(&psd((3, 2, 1), (8, 3), &[], 1, 0, &[10, 20, 30, 40, 50, 60]));
        assert_eq!(
            (image.format(), image.data()),
            (Format::RGB8, &[10, 30, 50, 20, 40, 60][..])
        );
        assert_eq!(image.info().color.icc.as_deref(), Some(&b"icc"[..]));
        // How clear it is: colors come off the white they're on.
        let data = [255, 127, 191, 128];
        assert_eq!(
            read(&psd((4, 1, 1), (8, 3), &[], -1, 0, &data)).data(),
            [255, 0, 128, 128]
        );
        // Something else that's kept there.
        assert_eq!(read(&psd((4, 1, 1), (8, 3), &[], 1, 0, &data)).data(), data);
        let image = read(&psd((1, 2, 1), (16, 1), &[], 0, 0, &[0x12, 0x34, 0xAB, 0xCD]));
        assert_eq!(
            image.data(),
            [0x1234u16.to_ne_bytes(), 0xABCDu16.to_ne_bytes()].concat()
        );
    }

    #[test]
    fn runs_ink_and_palettes() {
        let data = [0, 2, 0, 4, 0xFE, 7, 2, 1, 2, 3];
        assert_eq!(
            read(&psd((1, 3, 2), (8, 1), &[], 0, 1, &data)).data(),
            [7, 7, 7, 1, 2, 3]
        );
        assert_eq!(
            read(&psd((4, 1, 1), (8, 4), &[], 0, 0, &[0, 255, 255, 255])).data(),
            [0, 255, 255]
        );
        let mut palette = vec![0; 768];
        (palette[3], palette[259], palette[515]) = (10, 20, 30);
        assert_eq!(read(&psd((1, 1, 1), (8, 2), &palette, 0, 0, &[3])).data(), [10, 20, 30]);
        assert_eq!(
            read(&psd((1, 3, 1), (1, 0), &[], 0, 0, &[0b0100_0000])).data(),
            [255, 0, 255]
        );
        assert!(crate::read(&psd((3, 1, 1), (8, 9), &[], 0, 0, &[0; 12]), "").is_err());
        assert!(crate::read(&psd((3, 16000, 16000), (8, 3), &[], 0, 0, &[0; 100]), "").is_err());
        // At 8 pixels a byte this packs into 4 MB, but what comes out doesn't.
        assert!(crate::read(&psd((1, 16000, 2000), (1, 0), &[], 0, 0, &[0; 100]), "").is_err());
    }
}
