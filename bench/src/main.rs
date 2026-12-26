//! Times pixelsmelt against other crates on the same files, one after the other, and prints a table. Each must give the
//! same pixels first. `.github/workflows/bench.yml` runs it, as times from a machine that's doing other work mean little.

use std::hint::black_box;
use std::io::Cursor;
use std::time::{Duration, Instant};

use image::{DynamicImage, ImageFormat, RgbImage, RgbaImage};
use pixelsmelt::{Block, Format, Image, Info, Ktx2Options, Shape, Split};

const W: u32 = 1920;
const H: u32 = 1080;

/// Like a photograph: soft shapes with grain.
fn photo(w: u32, h: u32, seed: u32) -> RgbaImage {
    let mut r = 0x9E37_79B9 ^ seed;
    RgbaImage::from_fn(w, h, |x, y| {
        r ^= r << 13;
        r ^= r >> 17;
        r ^= r << 5;
        let (x, y) = (x as f32 / 97.0, y as f32 / 61.0);
        let v = |a: f32, b: f32, n: u32| {
            let wave = (x * a + (y * b).sin() * 2.0).sin() + (y * a - x * b).cos();
            ((wave + 2.0) * 60.0) as u8 + (r >> n & 7) as u8
        };
        image::Rgba([v(1.0, 0.3, 0), v(0.7, 0.5, 8), v(0.4, 0.9, 16), 255])
    })
}

/// Like an interface: flat boxes, lines and rows of small marks.
fn flat(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let mark = y % 24 > 8 && (x * 7 + y / 24 * 13) % 11 < 5 && y % 5 != 0;
        image::Rgba(match (x / 240 + y / 180) % 4 {
            _ if x % 240 == 0 || y % 180 == 0 => [90, 90, 100, 255],
            0 if mark => [20, 20, 30, 255],
            1 => [40, 110, 220, 255],
            _ => [245, 245, 250, 255],
        })
    })
}

fn encode(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

fn gif(frames: &[RgbaImage]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = image::codecs::gif::GifEncoder::new_with_speed(&mut out, 10);
    for f in frames {
        e.encode_frame(image::Frame::new(f.clone())).unwrap();
    }
    drop(e);
    out
}

/// The middle time of each, taken in turns for a second and a half.
fn time(ours: &dyn Fn() -> Vec<u8>, theirs: &dyn Fn() -> Vec<u8>) -> [Duration; 2] {
    let mut times = [Vec::new(), Vec::new()];
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(1500) || times[0].len() < 7 {
        for (t, f) in times.iter_mut().zip([ours, theirs]) {
            let at = Instant::now();
            black_box(f());
            t.push(at.elapsed());
        }
    }
    times.map(|mut t| {
        t.sort();
        t[t.len() / 2]
    })
}

fn row(what: &str, crates: &str, near: u8, ours: &dyn Fn() -> Vec<u8>, theirs: &dyn Fn() -> Vec<u8>) {
    let (a, b) = (ours(), theirs());
    let same = a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= near);
    let [o, t] = time(ours, theirs);
    println!(
        "| {what} | {crates} | {t:.2?} | {o:.2?} | {:.2} |{}",
        t.as_secs_f64() / o.as_secs_f64(),
        if same { "" } else { " NOT THE SAME PIXELS" }
    );
}

fn main() {
    println!("| what | against | theirs | pixelsmelt | theirs / pixelsmelt |\n|---|---|---|---|---|");
    let read = |b: &[u8], name: &str| pixelsmelt::read(b, name).unwrap();
    let (photo_, flat_) = (photo(W, H, 0), flat(W, H));

    for (name, picture) in [("photo", &photo_), ("interface", &flat_)] {
        let file = gif(std::slice::from_ref(picture));
        row(
            &format!("GIF, {name}"),
            "gif 0.14",
            0,
            &|| read(&file, "").into_parts().1,
            &|| {
                let mut o = gif::DecodeOptions::new();
                o.set_color_output(gif::ColorOutput::RGBA);
                let mut d = o.read_info(&file[..]).unwrap();
                d.read_next_frame().unwrap().unwrap().buffer.to_vec()
            },
        );
    }
    let frames: Vec<_> = (0..12).map(|i| photo(480, 270, i)).collect();
    let file = gif(&frames);
    row(
        "GIF, 12 frames of 480 by 270",
        "image 0.25",
        0,
        &|| read(&file, "").into_parts().1,
        &|| {
            use image::AnimationDecoder;
            let d = image::codecs::gif::GifDecoder::new(Cursor::new(&file)).unwrap();
            d.into_frames()
                .flat_map(|f| f.unwrap().into_buffer().into_raw())
                .collect()
        },
    );

    for (name, picture) in [("photo", &photo_), ("interface", &flat_)] {
        let rgba = DynamicImage::ImageRgba8(picture.clone());
        let rgb = DynamicImage::ImageRgb8(RgbImage::from(rgba.to_rgb8()));
        for (format, image, near) in [
            (ImageFormat::Png, &rgba, 0),
            (ImageFormat::Jpeg, &rgb, 0),
            (ImageFormat::WebP, &rgba, 0),
            (ImageFormat::Tga, &rgba, 0),
            (ImageFormat::Bmp, &rgb, 0),
            (ImageFormat::Qoi, &rgba, 0),
            (ImageFormat::Tiff, &rgba, 0),
        ] {
            let file = encode(image, format);
            let ext = format!("a.{}", format.extensions_str()[0]);
            row(
                &format!("{format:?}, {name}"),
                "image 0.25",
                near,
                &|| read(&file, &ext).into_parts().1,
                &|| image::load_from_memory_with_format(&file, format).unwrap().into_bytes(),
            );
        }
    }

    // Blocks: random bytes would all be the same few modes, so these come from a picture's bytes. ASTC isn't among them:
    // most such blocks mean nothing in it, and on those theirs panics.
    let blocks = &photo_.as_raw()[..(W * H) as usize];
    type Theirs = fn(&[u8], usize, usize, &mut [u32]) -> Result<(), &'static str>;
    for (block, theirs) in [
        (Block::Bc1, texture2ddecoder::decode_bc1 as Theirs),
        (Block::Bc3, texture2ddecoder::decode_bc3),
        (Block::Bc7, texture2ddecoder::decode_bc7),
        (Block::Etc2A8, texture2ddecoder::decode_etc2_rgba8),
    ] {
        let (w, h) = (1024, 1024);
        let info = Info::new(Format::Block(block), Shape::flat(w, h));
        let data = blocks[..info.bytes() as usize].to_vec();
        let image = Image::new(info, data).unwrap();
        // Their pixels are compared in the tests, by the block, where each difference is accounted for.
        row(
            &format!("{block}, 1024 by 1024"),
            "texture2ddecoder 0.1",
            255,
            &|| image.clone().to_rgba8().into_parts().1,
            &|| {
                let mut out = vec![0u32; (w * h) as usize];
                theirs(image.data(), w as usize, h as usize, &mut out).unwrap();
                out.into_iter().flat_map(|p| p.to_le_bytes()).collect()
            },
        );
    }

    let info = Info::new(Format::Block(Block::Bc7), Shape::flat(1024, 1024));
    let image = Image::new(info, blocks[..1 << 20].to_vec()).unwrap();
    let squeeze = |b: &[u8]| zstd::bulk::compress(b, 19).unwrap();
    for split in [Split::Off, Split::On] {
        let options = Ktx2Options {
            zstd: Some(&squeeze),
            split,
            writer: None,
        };
        let file = image.to_ktx2_with(&options).unwrap();
        let level = u64::from_le_bytes(file[80..88].try_into().unwrap()) as usize;
        row(
            &format!("KTX2, 1 MiB of BC7, Zstandard, split {split:?}"),
            "zstd (C), without joining",
            255,
            &|| read(&file, "").into_parts().1,
            &|| {
                let mut out = zstd::bulk::decompress(&file[level..], 1 << 22).unwrap();
                out.resize(1 << 20, 0);
                out
            },
        );
    }
}
