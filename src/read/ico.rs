//! Windows icons and cursors: each size is a page, the largest read by default.

use super::bmp;
use crate::Kind;
use crate::bytes::{le16, le32, size, some, u8_at};
use crate::error::{Result, ensure};
use crate::load::{Options, Plan};

pub(super) fn plan(b: &[u8], options: Options) -> Result<Plan<'_>> {
    let kind = le16(b, 2)?;
    ensure!(
        le16(b, 0)? == 0 && matches!(kind, 1 | 2),
        Corrupt,
        "it doesn't start as an icon does"
    );
    let count = u32::from(le16(b, 4)?);
    ensure!(count > 0, Empty, "there are no pictures");
    // Its size, 256 being too much for its byte, and its bits.
    let entry = |i: u32| 6 + i as usize * 16;
    let of = |i: u32| -> Result<(u32, u16)> {
        let side = |at| u8_at(b, at).map(|v| if v == 0 { 256 } else { u32::from(v) });
        let bits = if kind == 1 { le16(b, entry(i) + 6)? } else { 0 };
        Ok((side(entry(i))? * side(entry(i) + 1)?, bits))
    };
    let mut best = (0, (0, 0));
    for i in 0..count {
        // Entries past the end of the file don't count.
        let Ok(area) = of(i) else { break };
        if area > best.1 {
            best = (i, area);
        }
    }
    let page = options.page(count, best.0)?;
    let at = entry(page);
    let inside = some(b, size(le32(b, at + 12)?), size(le32(b, at + 8)?));
    let mut plan = if inside.starts_with(b"\x89PNG") {
        super::plan(Kind::Png, inside, options)?
    } else {
        bmp::dib(inside, None)?
    };
    (plan.info.pages, plan.info.page) = (count, page);
    if kind == 2 {
        // Where a cursor points.
        let spot = format!("{} {}", le16(b, at + 4)?, le16(b, at + 6)?);
        plan.info.tags.push(("hotspot".into(), spot));
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use crate::{Format, Loader};

    /// An icon of 24-bit pictures of one color each, with every other column clear.
    fn ico(kind: u8, sizes: &[(u8, u8)]) -> Vec<u8> {
        let mut out = vec![0, 0, kind, 0, sizes.len() as u8, 0];
        let mut data = Vec::new();
        for &(side, color) in sizes {
            let start = 6 + 16 * sizes.len() + data.len();
            let n = u32::from(side);
            data.extend(40u32.to_le_bytes());
            data.extend(n.to_le_bytes());
            data.extend((n * 2).to_le_bytes());
            data.extend([1, 0, 24, 0]);
            data.extend([0; 24]);
            let side = usize::from(side);
            for _ in 0..side {
                let row = data.len();
                data.extend([color].repeat(side * 3));
                data.resize(row + (side * 3).next_multiple_of(4), 0);
            }
            for _ in 0..side {
                let row = data.len();
                data.resize(row + side.div_ceil(32) * 4, 0x55);
            }
            let len = (6 + 16 * sizes.len() + data.len() - start) as u32;
            out.extend([side as u8, side as u8, 0, 0, 3, 0, 24, 0]);
            out.extend(len.to_le_bytes());
            out.extend((start as u32).to_le_bytes());
        }
        out.extend(data);
        out
    }

    #[test]
    fn the_largest_or_any() {
        let file = ico(1, &[(3, 10), (5, 20), (2, 30)]);
        let image = crate::read(&file, "").unwrap();
        let info = image.info();
        assert_eq!((info.pages, info.page, image.width(), image.height()), (3, 1, 5, 5));
        assert_eq!(info.format, Format::RGBA8);
        assert_eq!(image.data()[..12], [20, 20, 20, 255, 20, 20, 20, 0, 20, 20, 20, 255]);
        assert_eq!(Loader::new().page(2).read(&file, "").unwrap().width(), 2);
        assert!(Loader::new().page(3).read(&file, "").is_err());
        let cursor = crate::read(&ico(2, &[(4, 9)]), "").unwrap();
        assert_eq!(cursor.info().tags, [("hotspot".to_owned(), "3 24".to_owned())]);
    }
}
