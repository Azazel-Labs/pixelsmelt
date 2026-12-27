//! Whole files: ones other libraries wrote, ones mipple split, and ones that are damaged.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat};
use pixelsmelt::{Block, Channels, ErrorKind, Format, Image, Info, Keep, Loader, Sample, Shape};

/// A picture with flat parts, slopes and noise, so that every way of coding one is used.
fn picture(w: u32, h: u32, channels: usize) -> Vec<u8> {
    let mut seed = 0x1234_5678u32;
    let mut out = Vec::new();
    for y in 0..h {
        for x in 0..w {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let v = match (x / 16 + y / 16) % 3 {
                0 => [200, 40, 90, 255],
                1 => [(x * 5) as u8, (y * 3) as u8, (x + y) as u8, 255 - (x * 2) as u8],
                _ => seed.to_le_bytes(),
            };
            out.extend_from_slice(&v[..channels]);
        }
    }
    out
}

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// Files of every kind that `image` can write, with the pixels they're of.
fn samples() -> Vec<(ImageFormat, DynamicImage, Vec<u8>)> {
    let (w, h) = (75, 53);
    let gray = DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, picture(w, h, 1)).unwrap());
    let rgb = DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, picture(w, h, 3)).unwrap());
    let rgba = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w, h, picture(w, h, 4)).unwrap());
    let wide = DynamicImage::ImageRgb16(rgb.to_rgb16());
    let mut out = Vec::new();
    for (format, of) in [
        (ImageFormat::Png, vec![&gray, &rgb, &rgba, &wide]),
        (ImageFormat::Bmp, vec![&gray, &rgb, &rgba]),
        (ImageFormat::Tga, vec![&gray, &rgb, &rgba]),
        (ImageFormat::Tiff, vec![&gray, &rgb, &rgba, &wide]),
        (ImageFormat::WebP, vec![&rgb, &rgba]),
        (ImageFormat::Qoi, vec![&rgb, &rgba]),
        (ImageFormat::Pnm, vec![&gray, &rgb]),
        (ImageFormat::Ico, vec![&rgba]),
        (ImageFormat::Gif, vec![&rgba]),
        (ImageFormat::Jpeg, vec![&gray, &rgb]),
    ] {
        out.extend(of.into_iter().map(|i| (format, i.clone(), encode(i, format))));
    }
    out
}

/// Everything there is to test on: those, and ours.
fn files() -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = samples()
        .into_iter()
        .map(|(f, i, b)| (format!("{f:?} {:?}.{}", i.color(), f.extensions_str()[0]), b))
        .collect();
    out.push(("two.gif".into(), include_bytes!("files/two.gif").to_vec()));
    let blocks = |b, shape| {
        let info = Info::new(Format::Block(b), shape);
        let data = (0..info.bytes()).map(|i| (i * 31) as u8).collect();
        Image::new(info, data).unwrap()
    };
    let cube = blocks(
        Block::Bc3,
        Shape {
            levels: 4,
            faces: 6,
            ..Shape::flat(16, 16)
        },
    );
    out.push(("cube.ktx2".into(), cube.to_ktx2().unwrap()));
    out.push((
        "volume.ktx2".into(),
        blocks(Block::Astc(6, 6), Shape::volume(20, 9, 5)).to_ktx2().unwrap(),
    ));
    let two = pixelsmelt::read(&out[out.len() - 3].1, "").unwrap();
    out.push(("two.ktx2".into(), two.to_ktx2().unwrap()));
    out.push(("two.png".into(), two.to_png().unwrap()));
    let options = pixelsmelt::Ktx2Options {
        zstd: Some(&squeezed),
        ..Default::default()
    };
    out.push(("squeezed.ktx2".into(), cube.to_ktx2_with(&options).unwrap()));
    out.push(("volume.dds".into(), dds(16, 8)));
    for entry in std::fs::read_dir("tests/files/mipple").unwrap() {
        let path = entry.unwrap().path();
        out.push((
            path.file_name().unwrap().to_string_lossy().into_owned(),
            std::fs::read(path).unwrap(),
        ));
    }
    out
}

/// A BC7 DDS with mipmaps, as `ddsfile` writes one.
fn dds(w: u32, h: u32) -> Vec<u8> {
    let mut dds = ddsfile::Dds::new_dxgi(ddsfile::NewDxgiParams {
        height: h,
        width: w,
        depth: None,
        format: ddsfile::DxgiFormat::BC7_UNorm_sRGB,
        mipmap_levels: Some(3),
        array_layers: Some(2),
        caps2: None,
        is_cubemap: false,
        resource_dimension: ddsfile::D3D10ResourceDimension::Texture2D,
        alpha_mode: ddsfile::AlphaMode::Straight,
    })
    .unwrap();
    for (i, v) in dds.data.iter_mut().enumerate() {
        *v = i as u8;
    }
    let mut out = Vec::new();
    dds.write(&mut out).unwrap();
    out
}

#[test]
fn what_others_write_is_read() {
    for (kind, image, file) in samples() {
        let name = format!("a.{}", kind.extensions_str()[0]);
        let ours = pixelsmelt::read(&file, &name).unwrap();
        assert!(ours.is_whole(), "{kind:?}");
        // GIF has only 256 colors and JPEG loses some, so for those what counts is what `image` reads back.
        let want = match kind {
            ImageFormat::Gif | ImageFormat::Jpeg => image::load_from_memory_with_format(&file, kind).unwrap(),
            _ => image,
        };
        let sixteen = matches!(want.color(), image::ColorType::Rgb16);
        assert_eq!(
            matches!(ours.format(), Format::Plain(_, Sample::U16)),
            sixteen,
            "{kind:?}"
        );
        let ours = ours.to_rgba8();
        let want = want.to_rgba8();
        assert_eq!((ours.width(), ours.height()), want.dimensions());
        let most = ours
            .data()
            .chunks_exact(4)
            .zip(want.as_raw().chunks_exact(4))
            // What color a clear pixel of a GIF is means nothing.
            .filter(|(a, b)| kind != ImageFormat::Gif || (a[3], b[3]) != (0, 0))
            .flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)))
            .max()
            .unwrap();
        // Two JPEG decoders needn't round alike.
        let near = if kind == ImageFormat::Jpeg { 4 } else { 0 };
        assert!(most <= near, "{kind:?}, off by {most}");
    }
}

#[test]
fn dds_from_ddsfile() {
    let file = dds(16, 8);
    let image = pixelsmelt::read(&file, "").unwrap();
    assert_eq!(
        image.shape(),
        Shape {
            levels: 3,
            layers: 2,
            ..Shape::flat(16, 8)
        }
    );
    assert_eq!(image.format(), Format::Block(Block::Bc7));
    // DDS has each layer's levels together, and here each level's layers are.
    let theirs = ddsfile::Dds::read(&mut &file[..]).unwrap();
    for layer in 0..2 {
        let data = theirs.get_data(layer).unwrap();
        let mut at = 0;
        for level in 0..3 {
            let v = image
                .view(pixelsmelt::Part {
                    layer,
                    level,
                    ..Default::default()
                })
                .unwrap();
            assert_eq!(v.data, &data[at..at + v.data.len()]);
            at += v.data.len();
        }
    }
}

#[test]
fn our_ktx2_by_the_ktx2_crate() {
    for (name, file) in files().iter().filter(|f| f.0.ends_with("e.ktx2") || f.0 == "two.ktx2") {
        let ours = pixelsmelt::read(file, "").unwrap();
        let theirs = ktx2::Reader::new(file).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let head = theirs.header();
        let s = ours.shape();
        assert_eq!((head.pixel_width, head.pixel_height), (s.width, s.height));
        assert_eq!((head.level_count, head.face_count), (s.levels, s.faces));
        assert_eq!(head.layer_count.max(1), s.layers.max(s.frames));
        let levels: Vec<&[u8]> = theirs.levels().map(|l| l.data).collect();
        for (level, data) in levels.iter().enumerate() {
            let first = ours
                .view(pixelsmelt::Part {
                    level: level as u32,
                    ..Default::default()
                })
                .unwrap();
            assert!(data.starts_with(first.data), "{name} level {level}");
        }
        assert!(theirs.dfd_blocks().next().is_some());
        assert!(theirs.key_value_data().any(|(k, _)| k == "KTXwriter"));
    }
}

/// mipple's own files, split by its own code: random blocks of every format that it has, 32 by 32 with mipmaps.
/// `tests/files/README.md` says how they were made.
#[test]
fn what_mipple_split_is_joined() {
    let mut seen = 0;
    for entry in std::fs::read_dir("tests/files/mipple").unwrap() {
        let path = entry.unwrap().path();
        let vk: u64 = path.file_stem().unwrap().to_str().unwrap().parse().unwrap();
        let image = pixelsmelt::open(&path).unwrap();
        let info = image.info();
        assert!(info.stored.ends_with("fields split"), "{}", info.stored);
        assert_eq!(
            info.shape,
            Shape {
                levels: 6,
                ..Shape::flat(32, 32)
            }
        );
        let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ vk;
        for (i, &b) in image.data().iter().enumerate() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            assert_eq!(b, seed as u8, "{} byte {i}", info.format);
        }
        seen += 1;
    }
    assert_eq!(seen, 28);
}

/// A stand-in for a compressor: Zstandard's way of saying that what follows isn't compressed.
fn stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x28, 0xB5, 0x2F, 0xFD, 0xA0];
    out.extend((data.len() as u32).to_le_bytes());
    let mut chunks = data.chunks(1 << 16).peekable();
    while let Some(c) = chunks.next() {
        let head = (c.len() as u32) << 3 | u32::from(chunks.peek().is_none());
        out.extend(&head.to_le_bytes()[..3]);
        out.extend(c);
    }
    out
}

/// Zstandard data that is compressed, and has room for a checksum at its end. The checksum is wrong.
fn squeezed(data: &[u8]) -> Vec<u8> {
    let mut out = ruzstd::encoding::compress_to_vec(data, ruzstd::encoding::CompressionLevel::Fastest);
    out[4] |= 4;
    out.extend([0; 4]);
    out
}

/// Checksums are passed over: a level is what its data makes.
#[test]
fn compressed_with_a_checksum() {
    let info = Info::new(Format::Block(Block::Bc1), Shape::flat(256, 256));
    let data: Vec<u8> = (0..info.bytes()).map(|i| (i / 8 % 40) as u8).collect();
    let image = Image::new(info, data).unwrap();
    let options = pixelsmelt::Ktx2Options {
        zstd: Some(&squeezed),
        ..Default::default()
    };
    let file = image.to_ktx2_with(&options).unwrap();
    assert!(file.len() < image.data().len() / 4, "{}", file.len());
    let back = pixelsmelt::read(&file, "").unwrap();
    assert!(back.is_whole() && back.data() == image.data());
}

#[test]
fn split_and_compressed_there_and_back() {
    let info = Info::new(
        Format::Block(Block::Bc7),
        Shape {
            levels: 7,
            ..Shape::flat(64, 64)
        },
    );
    let data = (0..info.bytes()).map(|i| (i * i / 7) as u8).collect();
    let image = Image::new(info, data).unwrap();
    for split in [pixelsmelt::Split::Off, pixelsmelt::Split::Auto, pixelsmelt::Split::On] {
        let options = pixelsmelt::Ktx2Options {
            zstd: Some(&stored),
            split,
            writer: Some("a test"),
        };
        let back = pixelsmelt::read(&image.to_ktx2_with(&options).unwrap(), "").unwrap();
        assert!(back.data() == image.data(), "{split:?}");
        assert_eq!(back.info().stored.ends_with("split"), split == pixelsmelt::Split::On);
    }
}

/// `probe` says exactly what `read` gives, whatever's kept.
#[test]
fn probing_agrees_with_reading() {
    for (name, file) in files() {
        for keep in [Keep::ALL, Keep::FIRST] {
            let loader = Loader::new().keep(keep);
            let info = loader.probe(&file, &name).unwrap();
            let image = loader.read(&file, &name).unwrap();
            assert_eq!(&info, image.info(), "{name}");
            assert_eq!(image.data().len() as u64, info.bytes());
        }
        // The first picture is the same whether the rest was read or not.
        let all = pixelsmelt::read(&file, &name).unwrap();
        let first = Loader::new().keep(Keep::FIRST).read(&file, &name).unwrap();
        assert!(all.data().starts_with(first.data()) || all.shape().depth > 1, "{name}");
    }
}

/// Files cut anywhere and with any bytes changed give an error or an image, and one that was only cut is said to be.
#[test]
fn damage_never_panics() {
    let loader = Loader::new().max_bytes(1 << 24);
    let mut seed = 0xDEAD_BEEFu32;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n.max(1)
    };
    for (name, file) in files() {
        for i in 0..150 {
            // The first bytes, where headers are, more than the rest.
            let n = if i < 90 { i.min(file.len()) } else { random(file.len()) };
            match loader.read(&file[..n], &name) {
                Ok(image) => assert_eq!(image.data().len() as u64, image.info().bytes()),
                Err(e) => assert_ne!(e.kind(), ErrorKind::Invalid, "{name}: {e}"),
            }
        }
        for i in 0..1500 {
            let mut bad = file.clone();
            for _ in 0..=random(4) {
                let at = if i % 3 == 0 {
                    random(file.len())
                } else {
                    random(file.len().min(200))
                };
                bad[at] = [0, 0xFF, 0x7F, 0x80, random(256) as u8][random(5)];
            }
            if let Ok(image) = loader.read(&bad, &name) {
                let info = loader.probe(&bad, &name).unwrap();
                assert_eq!(&info, image.info(), "{name}");
                assert_eq!(image.data().len() as u64, info.bytes(), "{name}");
            }
        }
    }
}

/// Half a file isn't said to be whole.
#[test]
fn a_file_cut_in_half_says_so() {
    for (name, file) in files() {
        if let Ok(image) = pixelsmelt::read(&file[..file.len() / 2], &name) {
            assert!(!image.is_whole(), "{name}");
        }
    }
}

#[test]
fn gray_stays_gray() {
    for (kind, image, file) in samples() {
        if let (DynamicImage::ImageLuma8(_), true) = (&image, kind != ImageFormat::Bmp) {
            let ours = pixelsmelt::read(&file, &format!("a.{}", kind.extensions_str()[0])).unwrap();
            assert_eq!(ours.format(), Format::Plain(Channels::Gray, Sample::U8), "{kind:?}");
        }
    }
}

/// Broken GIFs, against the `gif` crate. It refuses many that browsers show and we read, and of those
/// we say that they aren't whole. The exceptions have lost nothing: an extension of a kind that nobody knows, which the
/// specification says to skip; a frame that sticks out of the picture; and nonsense after a frame's last pixel. A few
/// more can't be told: codes that are changed and still make as many pixels as there should be.
#[test]
fn broken_gifs_are_said_to_be() {
    use image::AnimationDecoder;
    let theirs = |b: &[u8]| -> Option<Vec<Vec<u8>>> {
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(b)).ok()?.into_frames();
        frames.map(|f| f.ok().map(|f| f.into_buffer().into_raw())).collect()
    };
    let big = samples().into_iter().find(|s| s.0 == ImageFormat::Gif).unwrap().2;
    let loader = Loader::new().max_bytes(1 << 24);
    let mut seed = 77u32;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    let (mut same, mut more, mut skipped, mut unlike, mut hidden) = (0, 0, 0, 0, 0);
    for file in [include_bytes!("files/two.gif").to_vec(), big] {
        let good = pixelsmelt::read(&file, "").unwrap();
        for _ in 0..6000 {
            let mut bad = file.clone();
            let at = random(file.len());
            bad[at] = random(256) as u8;
            let Ok(ours) = loader.read(&bad, "") else { continue };
            match theirs(&bad) {
                Some(theirs) if ours.is_whole() => {
                    let clear = |p: &[u8]| p[3] == 0;
                    let theirs = theirs.concat();
                    let ok = theirs.len() == ours.data().len()
                        && ours
                            .data()
                            .chunks_exact(4)
                            .zip(theirs.chunks_exact(4))
                            .all(|(a, b)| a == b || clear(a) && clear(b));
                    if ok {
                        same += 1;
                    } else {
                        unlike += 1;
                        println!("byte {at} of {}, {} to {}: unlike", file.len(), file[at], bad[at]);
                    }
                }
                None if ours.is_whole() => {
                    let frame = file[at.saturating_sub(8)..at].contains(&0x2C);
                    if file[at - 1] == 0x21 || frame || ours == good {
                        skipped += 1;
                        continue;
                    }
                    hidden += 1;
                }
                None => more += 1,
                Some(_) => {}
            }
        }
    }
    println!("{same} the same, {more} more that we say are broken, {skipped} more that lost nothing, {hidden} untold");
    assert_eq!(unlike, 0);
    assert!(hidden * 100 < more);
    assert!(same > 5000 && more > 1000);
}
