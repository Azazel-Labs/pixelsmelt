<div align="center">

# pixelsmelt

[![CI](https://github.com/Azazel-Labs/pixelsmelt/actions/workflows/ci.yml/badge.svg)](https://github.com/Azazel-Labs/pixelsmelt/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/pixelsmelt)](https://crates.io/crates/pixelsmelt)
[![docs.rs](https://img.shields.io/docsrs/pixelsmelt)](https://docs.rs/pixelsmelt)
[![Rust 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange?logo=rust)](https://www.rust-lang.org)
[![License: MIT-0](https://img.shields.io/badge/license-MIT--0-blue)](LICENSE)

</div>

**pixelsmelt reads 20 kinds of image file into one description of an image, in pure Rust.** A photo, an animated GIF, a
cube map in BC7 blocks and a volume of ASTC all come out as the same type: how big it is along every way an image can
extend, what its pixels are, what its alpha and colors mean, and the pixels.

It does for images what [polysmelt](https://github.com/Azazel-Labs/polysmelt) does for 3D models.

## Why pixelsmelt

- **One shape for everything.** Width, height, depth, mipmap levels, frames, layers and faces mean the same in every
  format. Rows start at the top, photos are upright, and every frame of an animation is the whole picture.
  [What every reader guarantees →](docs/consistency.md)
- **Blocks stay blocks.** BC1 to BC7, ETC1, ETC2, EAC, ASTC and PVRTC come out as a GPU reads them, and are
  decompressed when asked, whichever file they were in.
- **Whichever reader is faster.** PNG, JPEG and WebP use the crates that are quickest at them, and GIF, among others, has
  its own. [Timed against other crates →](docs/performance.md)
- **Made for running programs.** Compressed textures are unpacked at load time with no C, in the browser too. That
  includes the rearranged blocks that mipple makes to compress better, which are put back as they were.
- **Safe with files from anywhere.** There's no `unsafe`. A damaged file gives what it has, and says so, or an error. It
  never panics, and a header that claims a huge size gets no memory for it.

## Quick start

```toml
[dependencies]
pixelsmelt = "0.1"
```

```rust no_run
fn main() -> pixelsmelt::Result<()> {
    let image = pixelsmelt::open("textures/clouds.dds")?;
    let info = image.info();
    println!("{} by {} by {}, {} levels, {}", info.shape.width, info.shape.height, info.shape.depth,
        info.shape.levels, info.format);

    // Ready for a GPU as it is: each part, with its bytes.
    for view in image.views() {
        upload(view.part.level, view.part.layer, view.data);
    }

    // Or as 8-bit RGBA to look at, whatever it was.
    let rgba = image.to_rgba8();
    Ok(())
}

fn upload(level: u32, layer: u32, data: &[u8]) {}
```

`probe` says all of that without reading a pixel. A `Loader` reads only part of a file, or limits how large it may be:

```rust no_run
use pixelsmelt::{Keep, Loader};

fn thumbnail(bytes: &[u8], name: &str) -> pixelsmelt::Result<pixelsmelt::Image> {
    let first = Loader::new().keep(Keep::FIRST).max_bytes(256 << 20).read(bytes, name)?;
    Ok(first.to_rgba8())
}
```

An animation can be read a frame at a time, which takes the memory of one picture however long it is:

```rust no_run
fn play(gif: Vec<u8>) -> pixelsmelt::Result<()> {
    let mut frames = pixelsmelt::frames(gif, "a.gif")?;
    while let Some(image) = frames.next_frame() {
        let pixels = image?.data();
    }
    Ok(())
}
```

From the command line, `cargo run --example inspect -- in.dds` prints what a file holds, and
`cargo run --example convert -- in.dds out.ktx2` converts one.

[A tour of the API →](docs/guide.md)

## Formats

| Kind | Formats |
| --- | --- |
| Pictures | PNG, JPEG, WebP, GIF, BMP, TGA, QOI, TIFF, PSD, PCX, ICO and CUR, PBM PGM PPM PAM |
| Animations | GIF, APNG, animated WebP, KTX2 |
| HDR | Radiance HDR, PFM, float TIFF, and float DDS, KTX, KTX2 and VTF |
| Textures (mipmaps, arrays, cubes, volumes) | DDS, KTX, KTX2, PVR, VTF, `.astc` |
| Lookup tables | `.cube` |

Out: KTX2, which holds nearly everything an image here can be, and PNG or APNG to look at.
[Every format, what's read of it and what isn't →](docs/formats.md)

## In the browser

Every format is a cargo feature, and all of them build for WebAssembly. Without the `fs` feature, images are read from
memory. `default-features = false, features = ["minimal"]` has the 15 formats that need no other crate.

## Minimum Rust

Rust 1.88.

## License

MIT-0. See [LICENSE](LICENSE).
