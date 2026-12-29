# Changelog

## 0.1.6

- A GIF with no table of colors is a clear picture, as in browsers. It was refused, and the smallest clear GIFs that web
  pages use are made that way.

## 0.1.5

- `frames` and `Loader::frames` read an animation a frame at a time. A GIF of a thousand frames takes the memory of one
  picture and its file, rather than of a thousand pictures. `Frames::seek` goes to any of them.

## 0.1.4

- A few bytes that claim to be a large bitmap, TIFF or Photoshop file of less than 8 bits a pixel are refused before any
  room is made for it. Up to eight times too much was allowed.
- One dependency less: `twox-hash`, which worked out a checksum of Zstandard data that nothing compared.

## 0.1.3

- TGA files of long runs are read faster, most kinds of block are decompressed 5 to 20% faster, and pictures stored on
  their side are turned about twice as fast.
- A program that has pixelsmelt is about 130 KB smaller with the same features. Nothing it reads has changed.
- An error from inside a PNG or a WebP has what went wrong in its message, as before, but no longer as its `source`.

## 0.1.2

- `Info::cut_from` says what the file has when `Loader::keep` left some of it out, so the first frame of an animation
  is known to be one.
- `Block::decompress` decompresses blocks that a program keeps itself into memory it gives.
- `to_rgba8` no longer copies pixels that are 8-bit RGBA already.

## 0.1.1

Builds with Rust 1.88 and newer, instead of 1.96.

## 0.1.0

The first version: 20 kinds of file read into one `Image`, blocks decompressed on the CPU, KTX2 and PNG written, and
mipple's field split joined at load time.
