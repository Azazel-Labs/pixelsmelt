# Changelog

## Unreleased

- TGA files of long runs are read faster.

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
