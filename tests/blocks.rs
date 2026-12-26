//! Block decoders against `texture2ddecoder`, which was written by other people from other sources, over random blocks.

use pixelsmelt::{Block, Channels, Format, Image, Sample};

type Decode = fn(&[u8], &mut [u32]);

/// Random blocks, one under another, decoded by both. Channels past `count` aren't looked at.
fn compare(block: Block, theirs: Decode, count: usize, tolerance: i32, skip: impl Fn(&[u8], &[u8]) -> bool) {
    const N: usize = 20_000;
    let format = Format::Block(block);
    let (w, h) = format.unit_size();
    let size = format.unit_bytes();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut blocks = vec![0u8; N * size];
    for (i, b) in blocks.iter_mut().enumerate() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = seed as u8;
        // BC7's later modes are rare at random.
        if block == Block::Bc7 && i % size == 0 {
            let mode = i / size % 8;
            *b = (*b << mode << 1) | 1 << mode;
        }
    }
    let image = Image::flat(format, w, h * N as u32, blocks.clone()).unwrap().to_rgba8();
    let pixels = (w * h) as usize;
    let mut looked_at = 0;
    for (i, (b, ours)) in blocks
        .chunks_exact(size)
        .zip(image.data().chunks_exact(pixels * 4))
        .enumerate()
    {
        if skip(b, ours) {
            continue;
        }
        let mut out = vec![0u32; pixels];
        theirs(b, &mut out);
        // Theirs are blue first.
        let want: Vec<[u8; 4]> = out
            .iter()
            .map(|v| v.to_le_bytes())
            .map(|[b, g, r, a]| [r, g, b, a])
            .collect();
        looked_at += 1;
        for (p, (o, w)) in ours.chunks_exact(4).zip(&want).enumerate() {
            // Where it's clear, what color it is means nothing.
            if count == 4 && o[3] == 0 && w[3] == 0 {
                continue;
            }
            let off = (0..count).any(|c| (i32::from(o[c]) - i32::from(w[c])).abs() > tolerance);
            assert!(!off, "{block} block {i} {b:02X?}, pixel {p}: {o:?}, not {w:?}");
        }
    }
    println!("{block}: {looked_at} blocks compared");
    assert!(looked_at > N / 100);
}

fn all(_: &[u8], _: &[u8]) -> bool {
    false
}

#[test]
fn bc() {
    // They cut where we round.
    compare(Block::Bc1, texture2ddecoder::decode_bc1a_block, 4, 1, all);
    // Theirs has holes in the color half, which Direct3D says there are none of.
    let holes = |b: &[u8], _: &[u8]| u16::from_le_bytes([b[8], b[9]]) <= u16::from_le_bytes([b[10], b[11]]);
    compare(Block::Bc2, texture2ddecoder::decode_bc2_block, 4, 1, holes);
    compare(Block::Bc3, texture2ddecoder::decode_bc3_block, 4, 1, holes);
    compare(Block::Bc4, texture2ddecoder::decode_bc4_block, 1, 1, all);
    compare(Block::Bc5, texture2ddecoder::decode_bc5_block, 2, 1, all);
    compare(Block::Bc7, texture2ddecoder::decode_bc7_block, 4, 0, all);
}

#[test]
fn etc() {
    compare(Block::Etc2, texture2ddecoder::decode_etc2_rgb_block, 3, 0, all);
    compare(Block::Etc2A8, texture2ddecoder::decode_etc2_rgba8_block, 4, 0, all);
    compare(Block::Etc2A1, texture2ddecoder::decode_etc2_rgba1_block, 4, 0, all);
}

/// BC6H against Microsoft's texconv, which is what Direct3D's rules are judged by: 32 random blocks of each of the 14
/// modes, unsigned and then signed. The file has a hash of what texconv made of each.
#[test]
fn bc6h() {
    let mut seed = 0x6a09_e667_f3bc_c908u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        u128::from(seed)
    };
    let mut blocks = Vec::new();
    for mode in [0, 1, 2, 6, 10, 14, 18, 22, 26, 30, 3, 7, 11, 15u128] {
        let bits = if mode < 2 { 2 } else { 5 };
        for _ in 0..32 {
            let r = next() | next() << 64;
            blocks.push(((r & !((1 << bits) - 1)) | mode).to_le_bytes());
        }
    }
    let text = include_str!("files/bc6h_texconv.txt");
    let want: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(want.len(), blocks.len() * 2);
    for (i, want) in want.iter().enumerate() {
        let (block, tag) = if i < blocks.len() {
            (Block::Bc6h, "u")
        } else {
            (Block::Bc6hS, "s")
        };
        let image = Image::flat(Format::Block(block), 4, 4, blocks[i % blocks.len()].to_vec())
            .unwrap()
            .decompress();
        // They're of three channels, with nothing for alpha.
        assert_eq!(image.format(), Format::Plain(Channels::Rgb, Sample::F16));
        let mut hash = 0x811c_9dc5u32;
        for v in image.data().as_chunks().0 {
            for b in u16::from_ne_bytes(*v).to_le_bytes() {
                hash = (hash ^ u32::from(b)).wrapping_mul(0x0100_0193);
            }
        }
        assert_eq!(format!("{tag} {hash:08x}"), *want, "block {i}");
    }
}

/// EAC's 11-bit kinds against the Khronos Data Format Specification written out plainly, as `texture2ddecoder` cuts them
/// to 8 bits its own way.
#[test]
fn eac() {
    let mut seed = 3u32;
    for n in 0..5000 {
        let b: Vec<u8> = (0..8)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        // The steps come from the 8-bit kind, which is checked above: base 128 and multiplier 1 show the table.
        let alpha = [&[128, 0x10 | b[1] & 15][..], &b[2..], &[0; 8]].concat();
        let steps = Image::flat(Format::Block(Block::Etc2A8), 4, 4, alpha)
            .unwrap()
            .to_rgba8();
        for signed in [false, true] {
            let block = if signed { Block::EacR11S } else { Block::EacR11 };
            let image = Image::flat(Format::Block(block), 4, 4, b.clone()).unwrap().decompress();
            for (i, v) in image.data().as_chunks().0.iter().enumerate() {
                let step = i32::from(steps.data()[i * 4 + 3]) - 128;
                let by = i32::from(b[1] >> 4) * 8;
                let step = step * if by == 0 { 1 } else { by };
                let (got, want) = if signed {
                    let v11 = (i32::from(b[0] as i8).max(-127) * 8 + step).clamp(-1023, 1023);
                    (f64::from(i16::from_ne_bytes(*v)) / 32767.0, f64::from(v11) / 1023.0)
                } else {
                    let v11 = (i32::from(b[0]) * 8 + 4 + step).clamp(0, 2047);
                    (f64::from(u16::from_ne_bytes(*v)) / 65535.0, f64::from(v11) / 2047.0)
                };
                assert!(
                    (got - want).abs() < 1.0 / 32767.0,
                    "{block} block {n}, pixel {i}: {got}, not {want}"
                );
            }
        }
    }
}

/// PVRTC's pixels are made from more than one block, so whole pictures of them are compared.
#[test]
fn pvrtc() {
    let mut seed = 0xA076_1D64_78BD_642Fu64;
    let mut looked_at = 0;
    for (block, bw) in [(Block::Pvrtc4Bpp, 4), (Block::Pvrtc2Bpp, 8)] {
        for (across, down) in [(2, 2), (4, 4), (16, 16), (8, 2), (2, 16), (64, 32)] {
            let (w, h) = (across * bw, down * 4);
            for _ in 0..20 {
                let blocks: Vec<u8> = (0..across * down * 8)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        seed as u8
                    })
                    .collect();
                let mut out = vec![0u32; w * h];
                match block {
                    Block::Pvrtc4Bpp => texture2ddecoder::decode_pvrtc_4bpp(&blocks, w, h, &mut out),
                    _ => texture2ddecoder::decode_pvrtc_2bpp(&blocks, w, h, &mut out),
                }
                .unwrap();
                let ours = Image::flat(Format::Block(block), w as u32, h as u32, blocks)
                    .unwrap()
                    .to_rgba8();
                for (i, (o, t)) in ours.data().as_chunks().0.iter().zip(&out).enumerate() {
                    let [b, g, r, a] = t.to_le_bytes();
                    assert_eq!(*o, [r, g, b, a], "{block}, {w} by {h}, pixel {}, {}", i % w, i / w);
                    looked_at += 1;
                }
            }
        }
    }
    assert!(looked_at > 100_000);
}

#[test]
fn astc() {
    for (w, h) in [(4, 4), (5, 4), (6, 6), (8, 5), (10, 8), (12, 12)] {
        // Blocks that mean nothing, and HDR ones, are magenta. Theirs reads outside of some of them and panics.
        let magenta = |_: &[u8], ours: &[u8]| ours.chunks_exact(4).all(|p| *p == [255, 0, 255, 255]);
        let theirs: Decode = match (w, h) {
            (4, 4) => |b, o| texture2ddecoder::decode_astc_block(b, 4, 4, o),
            (5, 4) => |b, o| texture2ddecoder::decode_astc_block(b, 5, 4, o),
            (6, 6) => |b, o| texture2ddecoder::decode_astc_block(b, 6, 6, o),
            (8, 5) => |b, o| texture2ddecoder::decode_astc_block(b, 8, 5, o),
            (10, 8) => |b, o| texture2ddecoder::decode_astc_block(b, 10, 8, o),
            _ => |b, o| texture2ddecoder::decode_astc_block(b, 12, 12, o),
        };
        compare(Block::Astc(w, h), theirs, 4, 1, magenta);
    }
}
