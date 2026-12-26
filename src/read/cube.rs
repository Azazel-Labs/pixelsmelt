//! `.cube`: a color lookup table, as text. One of three dimensions is a volume with red across, green down and blue
//! deep; one of one dimension is a single row.

use crate::bytes::{can_make, fill, size};
use crate::error::{Result, bail, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Color, Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let mut shape = None;
    let mut tags = Vec::new();
    let mut start = 0;
    for line in b.split_inclusive(|&c| c == b'\n') {
        let text = String::from_utf8_lossy(&line[..line.len().min(512)]);
        let text = text.trim();
        let (key, value) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let value = value.trim();
        let side = || match value.parse::<u32>() {
            Ok(n @ 2..=65536) => Ok(n),
            _ => bail!(Corrupt, "a table of {value:?}"),
        };
        match key {
            "" => {}
            _ if key.starts_with('#') => {}
            "LUT_3D_SIZE" | "LUT_1D_SIZE" if shape.is_some() => {
                bail!(Unsupported, "two tables in one file aren't read");
            }
            "LUT_3D_SIZE" => {
                let n = side()?;
                shape = Some(Shape::volume(n, n, n));
            }
            "LUT_1D_SIZE" => shape = Some(Shape::flat(side()?, 1)),
            // The first row of numbers.
            _ if key.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.')) => break,
            _ if key
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_') =>
            {
                tags.push((key.to_owned(), value.trim_matches('"').to_owned()));
            }
            _ => bail!(Corrupt, "a line that means nothing in a lookup table"),
        }
        start += line.len();
    }
    let Some(shape) = shape else {
        bail!(Corrupt, "it doesn't say how large a table it is")
    };
    let mut info = Info::new(Format::RGB32F, shape).stored("text");
    // What it makes is nearly always shown as it is.
    info.color = Color::srgb();
    info.tags = tags;
    let data = &b[start..];
    Ok(Plan::new(info, move |want| {
        let need = size(want.bytes(Format::RGB32F));
        // "0 0 0" and the line's end are 6 bytes, and make 12.
        can_make(need, data.len(), 2)?;
        let mut out = Vec::with_capacity(need);
        let text = String::from_utf8_lossy(data);
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            for word in line.split_ascii_whitespace().take(3) {
                let Ok(v) = word.parse::<f32>() else {
                    bail!(Corrupt, "a number that isn't one")
                };
                out.extend(v.to_ne_bytes());
            }
            if out.len() >= need {
                break;
            }
        }
        ensure!(
            out.len() % 12 == 0 || out.len() < need,
            Corrupt,
            "a color without three numbers"
        );
        let whole = fill(&mut out, need)?;
        Ok(Pixels { data: out, whole })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table() {
        let mut text = "TITLE \"Warm\"\n# a comment\nLUT_3D_SIZE 2\nDOMAIN_MAX 1 1 1\n\n".to_owned();
        for i in 0..8 {
            text.push_str(&format!("{} {} {}\r\n", i & 1, i >> 1 & 1, i >> 2));
        }
        let image = crate::read(text.as_bytes(), "warm.cube").unwrap();
        assert_eq!(image.shape(), Shape::volume(2, 2, 2));
        assert_eq!(image.info().tags[0], ("TITLE".to_owned(), "Warm".to_owned()));
        let last: Vec<u8> = [1f32; 3].iter().flat_map(|v| v.to_ne_bytes()).collect();
        assert_eq!(image.data()[84..], last);
        assert!(crate::read(b"LUT_3D_SIZE 60000\n0 0 0", "a.cube").is_err());
        assert!(crate::read(b"hello there", "a.cube").is_err());
    }
}
