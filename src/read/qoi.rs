//! QOI.

use crate::bytes::{be32, can_make, size, u8_at};
use crate::error::{Result, ensure};
use crate::load::{Options, Pixels, Plan};
use crate::{Color, Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    ensure!(b.starts_with(b"qoif"), Corrupt, "it doesn't start as a QOI does");
    let shape = Shape::flat(be32(b, 4)?, be32(b, 8)?);
    let (channels, linear) = (u8_at(b, 12)?, u8_at(b, 13)? == 1);
    let format = if channels == 4 { Format::RGBA8 } else { Format::RGB8 };
    let mut info = Info::new(format, shape);
    info.color = if linear { Color::linear() } else { Color::srgb() }.declared();
    let data = &b[14..];
    Ok(Plan::new(info, move |want| {
        let need = size(want.bytes(format));
        // A byte is a run of 62 pixels at most.
        can_make(need, data.len(), 256)?;
        ensure!(!data.is_empty(), Truncated, "the file is cut short");
        let mut out = vec![0; need];
        let whole = if channels == 4 {
            unpack::<4>(data, &mut out)
        } else {
            unpack::<3>(data, &mut out)
        };
        Ok(Pixels { data: out, whole })
    }))
}

/// Pixels of `N` channels. Whether there were enough.
fn unpack<const N: usize>(mut data: &[u8], out: &mut [u8]) -> bool {
    let mut seen = [[0u8; 4]; 64];
    let mut px = [0u8, 0, 0, 255];
    let out = out.as_chunks_mut::<N>().0;
    let mut at = 0;
    while at < out.len() {
        let Some(&b) = data.split_off_first() else { return false };
        match b {
            0xFE => {
                let Some(&c) = data.split_off(..3).and_then(|c| c.first_chunk::<3>()) else {
                    return false;
                };
                px[..3].copy_from_slice(&c);
            }
            0xFF => {
                let Some(&c) = data.split_off(..4).and_then(|c| c.first_chunk::<4>()) else {
                    return false;
                };
                px = c;
            }
            // One seen before, which is where it was.
            0..=0x3F => {
                px = seen[usize::from(b)];
                out[at].copy_from_slice(&px[..N]);
                at += 1;
                continue;
            }
            0x40..=0x7F => {
                px[0] = px[0].wrapping_add((b >> 4 & 3).wrapping_sub(2));
                px[1] = px[1].wrapping_add((b >> 2 & 3).wrapping_sub(2));
                px[2] = px[2].wrapping_add((b & 3).wrapping_sub(2));
            }
            0x80..=0xBF => {
                let Some(&more) = data.split_off_first() else {
                    return false;
                };
                let g = (b & 63).wrapping_sub(32);
                px[0] = px[0].wrapping_add(g.wrapping_sub(8).wrapping_add(more >> 4));
                px[1] = px[1].wrapping_add(g);
                px[2] = px[2].wrapping_add(g.wrapping_sub(8).wrapping_add(more & 15));
            }
            _ => {
                let n = (usize::from(b & 63) + 1).min(out.len() - at);
                let mut one = [0; N];
                one.copy_from_slice(&px[..N]);
                out[at..at + n].fill(one);
                at += n;
                // The first pixel can be a run of what nothing has said yet.
                seen[hash(px)] = px;
                continue;
            }
        }
        seen[hash(px)] = px;
        out[at].copy_from_slice(&px[..N]);
        at += 1;
    }
    true
}

fn hash([r, g, b, a]: [u8; 4]) -> usize {
    let n = u32::from(r) * 3 + u32::from(g) * 5 + u32::from(b) * 7 + u32::from(a) * 11;
    n as usize % 64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_byte() {
        let mut b = b"qoif\0\0\0\x07\0\0\0\x01\x04\x01".to_vec();
        // Black twice, a color, a small step, a larger one, the color again, and one with alpha.
        b.extend([
            0xC1,
            0xFE,
            10,
            20,
            30,
            0x40 | 0b11_10_01,
            0x80 | 33,
            0x88,
            0,
            0xFF,
            1,
            2,
            3,
            4,
        ]);
        let at = hash([10, 20, 30, 255]) as u8;
        b[22] = at;
        b.extend([0, 0, 0, 0, 0, 0, 0, 1]);
        let image = crate::read(&b, "").unwrap();
        let px: Vec<&[u8]> = image.data().chunks(4).collect();
        assert_eq!(px[..3], [[0, 0, 0, 255], [0, 0, 0, 255], [10, 20, 30, 255]]);
        assert_eq!(
            px[3..],
            [[11, 20, 29, 255], [12, 21, 30, 255], [10, 20, 30, 255], [1, 2, 3, 4]]
        );
        assert_eq!(image.info().color, Color::linear().declared());
        assert!(!crate::read(&b[..20], "").unwrap().is_whole());
    }
}
