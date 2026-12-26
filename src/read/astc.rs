//! `.astc`: a small header and one level of blocks.

use std::borrow::Cow;

use super::texture::{Stored, gather};
use crate::bytes::{get, size, some};
use crate::error::{Result, ensure};
use crate::format::ASTC_SIZES;
use crate::load::{Options, Plan};
use crate::{Block, Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let head = get(b, 0, 16)?;
    ensure!(
        head.starts_with(&[0x13, 0xAB, 0xA1, 0x5C]),
        Corrupt,
        "it doesn't start as an ASTC file does"
    );
    let (w, h, d) = (head[4], head[5], head[6]);
    ensure!(d == 1, Unsupported, "3D blocks ({w}x{h}x{d}) aren't read");
    ensure!(ASTC_SIZES.contains(&(w, h)), Corrupt, "there are no {w}x{h} blocks");
    let size24 = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], 0]);
    let stored = Stored::As(Format::Block(Block::Astc(w, h)));
    // Slices of a volume in flat blocks.
    let info = Info::new(stored.format(), Shape::volume(size24(7), size24(10), size24(13)));
    Ok(Plan::new(info, move |want| {
        let n = size(want.bytes(stored.format()));
        gather(stored, want, b.len() - 16, |_| Cow::Borrowed(some(b, 16, n)))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file() {
        let mut b = vec![0x13, 0xAB, 0xA1, 0x5C, 8, 5, 1, 9, 0, 0, 5, 0, 0, 1, 0, 0];
        b.extend([7; 32]);
        let image = crate::read(&b, "").unwrap();
        assert_eq!((image.format(), image.width()), (Format::Block(Block::Astc(8, 5)), 9));
        assert_eq!(image.data(), [7; 32]);
        b[4] = 7;
        assert!(crate::read(&b, "").is_err());
    }
}
