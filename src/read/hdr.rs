//! Radiance's HDR: 8 bits each of red, green and blue with an exponent they share, made into floats.

use crate::bytes::{can_make, size};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Error, Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(
        b.starts_with(b"#?"),
        Corrupt,
        "it doesn't start as a Radiance file does"
    );
    let mut rest = b;
    let mut line = || {
        let end = rest
            .iter()
            .take(4096)
            .position(|&c| c == b'\n')
            .ok_or_else(Error::short)?;
        let line = &rest[..end];
        rest = &rest[end + 1..];
        Ok(String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned()) as Result<String>
    };
    let mut tags = Vec::new();
    line()?;
    loop {
        let l = line()?;
        if l.is_empty() {
            break;
        }
        if let Some((key, value)) = l.split_once('=')
            && !l.starts_with('#')
        {
            let (key, value) = (key.trim(), value.trim());
            match key {
                "FORMAT" if value == "32-bit_rle_xyze" => bail!(Unsupported, "XYZ colors aren't read"),
                "FORMAT" => {}
                _ => tags.push((key.to_owned(), value.to_owned())),
            }
        }
    }
    // Which way rows go and how many, then which way along them.
    let l = line()?;
    let words: Vec<&str> = l.split_ascii_whitespace().collect();
    let &[a, n, c, m] = &words[..] else {
        bail!(Corrupt, "no size")
    };
    let (Ok(rows), Ok(across)) = (n.parse::<u32>(), m.parse::<u32>()) else {
        bail!(Corrupt, "no size")
    };
    let orientation = match (a, c) {
        ("-Y", "+X") => 1,
        ("-Y", "-X") => 2,
        ("+Y", "-X") => 3,
        ("+Y", "+X") => 4,
        ("+X", "-Y") => 5,
        ("-X", "-Y") => 6,
        ("-X", "+Y") => 7,
        ("+X", "+Y") => 8,
        _ => bail!(Corrupt, "no size"),
    };
    let mut info = Info::new(Format::RGB32F, Shape::flat(across, rows)).stored("RGBE");
    info.color = info.color.declared();
    info.orientation = orientation;
    info.tags = tags;
    let data = rest;
    Ok(Plan::new(info, move |want| {
        // Old runs can be of any length, but none are of more than a row or so.
        can_make(size(want.bytes(Format::RGB32F)), data.len(), 4096)?;
        let w = across as usize;
        let mut out = Vec::with_capacity(w * rows as usize * 12);
        let mut row = vec![[0u8; 4]; w];
        let scale: Vec<f32> = (0..=255)
            .map(|e| if e == 0 { 0.0 } else { 2f32.powi(e - 136) })
            .collect();
        let mut data = data;
        let mut whole = true;
        for y in 0..rows {
            if !read_row(&mut data, &mut row) {
                ensure!(y > 0, Truncated, "the file is cut short");
                whole = false;
                break;
            }
            for &[r, g, b, e] in &row {
                let k = scale[usize::from(e)];
                for v in [r, g, b] {
                    out.extend_from_slice(&(f32::from(v) * k).to_ne_bytes());
                }
            }
        }
        out.resize(w * rows as usize * 12, 0);
        Ok(Pixels { data: out, whole })
    }))
}

/// Reads a row. Whether it was there.
fn read_row(data: &mut &[u8], row: &mut [[u8; 4]]) -> bool {
    let w = row.len();
    let mut take = |n: usize| data.split_off(..n);
    // New runs: this, then each channel by itself.
    let mut first = take(4);
    if let Some(&[2, 2, hi, lo]) = first.and_then(|f| f.first_chunk::<4>())
        && usize::from(hi) << 8 | usize::from(lo) == w
        && (8..0x8000).contains(&w)
    {
        for c in 0..4 {
            let mut x = 0;
            while x < w {
                let Some(&[n]) = take(1).and_then(|n| n.first_chunk()) else {
                    return false;
                };
                if n > 128 {
                    let n = usize::from(n - 128);
                    let Some(&[v]) = take(1).and_then(|n| n.first_chunk()) else {
                        return false;
                    };
                    row[x..].iter_mut().take(n).for_each(|p| p[c] = v);
                    x += n;
                } else {
                    let Some(v) = take(n.into()) else { return false };
                    if n == 0 {
                        return false;
                    }
                    row[x..].iter_mut().zip(v).for_each(|(p, &v)| p[c] = v);
                    x += usize::from(n);
                }
            }
        }
        return true;
    }
    // Old ones: whole pixels, with (1, 1, 1, n) for n more of the last.
    let (mut x, mut shift) = (0, 0);
    while x < w {
        let Some(&p) = first.or_else(|| take(4)).and_then(|p| p.first_chunk::<4>()) else {
            return false;
        };
        first = None;
        if p[..3] == [1, 1, 1] && x > 0 {
            let n = usize::from(p[3]).checked_shl(shift).unwrap_or(usize::MAX).min(w - x);
            let last = row[x - 1];
            row[x..x + n].fill(last);
            x += n;
            shift += 8;
        } else {
            row[x] = p;
            x += 1;
            shift = 0;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    fn floats(b: &[u8]) -> Vec<f32> {
        b.as_chunks().0.iter().map(|&v| f32::from_ne_bytes(v)).collect()
    }

    #[test]
    fn runs_old_and_new() {
        let mut b = b"#?RADIANCE\n# made by hand\nFORMAT=32-bit_rle_rgbe\nEXPOSURE=2\n\n-Y 2 +X 8\n".to_vec();
        // New: runs for three channels, and the exponent partly as it is.
        b.extend([2, 2, 0, 8, 136, 128, 136, 64, 136, 0, 2, 129, 129, 134, 130]);
        // Old: one pixel seven times more.
        b.extend([128, 0, 0, 128, 1, 1, 1, 7]);
        let image = crate::read(&b, "").unwrap();
        let v = floats(image.data());
        assert_eq!(v[..3], [1.0, 0.5, 0.0]);
        assert_eq!(v[6..9], [2.0, 1.0, 0.0]);
        assert_eq!(v[24..30], [0.5, 0.0, 0.0, 0.5, 0.0, 0.0]);
        assert_eq!(image.info().tags, [("EXPOSURE".to_owned(), "2".to_owned())]);
        let cut = crate::read(&b[..b.len() - 1], "").unwrap();
        assert!(!cut.is_whole() && floats(cut.data())[24..] == [0.0; 24]);
    }

    #[test]
    fn sideways() {
        let mut b = b"#?RGBE\n\n+X 2 +Y 1\n".to_vec();
        b.extend([128, 0, 0, 129, 0, 128, 0, 129]);
        let image = crate::read(&b, "").unwrap();
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(floats(image.data()), [1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
    }
}
