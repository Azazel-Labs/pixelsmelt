# Formats

Each is a cargo feature of the name given, and all are on by default. Those with no crate named are read by our own code
and make up the `minimal` feature.

## Pictures

| Feature | Files | What's read | What isn't | Crate |
| --- | --- | --- | --- | --- |
| `png` | `.png` `.apng` | Everything, with 16-bit samples kept and every frame of an APNG | | `png` |
| `jpeg` | `.jpg` `.jpeg` | Baseline and progressive, gray, color and CMYK, turned by EXIF | | `zune-jpeg` |
| `webp` | `.webp` | Lossy, lossless and animated | | `image-webp` |
| `gif` | `.gif` | Everything, every frame | | |
| `bmp` | `.bmp` `.dib` | 1 to 32 bits, bit masks, RLE, OS/2 | OS/2's Huffman coding | |
| `tga` | `.tga` | Palettes, gray, 15 to 32 bits, RLE, all four corners | | |
| `qoi` | `.qoi` | Everything | | |
| `tiff` | `.tif` `.tiff` | Strips and tiles, 1 to 16 bits, half and full floats, palettes, CMYK, LZW, Deflate, PackBits, predictors, any page | BigTIFF, JPEG and fax compression, YCbCr, Lab | `flate2` |
| `psd` | `.psd` `.psb` | The merged picture, 8 to 32 bits, gray, RGB, CMYK, indexed | Layers one by one, Lab, multichannel | |
| `pnm` | `.pbm` `.pgm` `.ppm` `.pam` `.pfm` | Text and binary, 8 and 16 bits, floats | | |
| `hdr` | `.hdr` | RGBE, run-length coded or not | XYZE | |
| `pcx` | `.pcx` | 1 to 24 bits | | |
| `ico` | `.ico` `.cur` | Any size in it, bitmaps, and PNGs if `png` is on | | |

## Textures

All of these can have mipmaps, and the arrays, cubes and volumes that their formats allow.

| Feature | Files | What's read | What isn't | Crate |
| --- | --- | --- | --- | --- |
| `dds` | `.dds` | Direct3D 9 and DX10 headers; BC1 to BC7 and plain formats | Packed video formats, typeless ones | |
| `ktx` | `.ktx` | BC, ETC1, ETC2, EAC, ASTC, PVRTC and plain formats, either byte order | | |
| `ktx2` | `.ktx2` | The same, plain or under Zstandard or zlib, animations, and mipple's field split | Basis Universal (ETC1S and UASTC) | `ruzstd`, `fdeflate` |
| `pvr` | `.pvr` | Versions 2 and 3, PVRTC among them | PVRTC-II | |
| `vtf` | `.vtf` | Versions 7.0 to 7.6, frames as an animation | | |
| `astc` | `.astc` | 2D blocks | 3D blocks | |
| `cube` | `.cube` | 1D and 3D lookup tables, as floats, with their domain in `Info::tags` | A file with both | |

## Blocks

BC1 to BC7 (signed ones too), ETC1, ETC2, EAC, PVRTC and ASTC of all 14 2D sizes are decompressed. ASTC's HDR blocks aren't:
they come out magenta, as the specification says a decoder without HDR must show them.

## Not read yet

OpenEXR, JPEG XL, AVIF, HEIC, JPEG 2000, GIMP, Aseprite, Basis Universal and PVRTC-II. A file of one of these is
`Unsupported`, and the message says which.

## Written

- **KTX2** holds everything here but color profiles: all formats, levels, layers, faces, slices and frames with their
  timing. Levels can be compressed with Zstandard by a function you give, as this crate has only the decompressor.
- **PNG** is for looking at. It has the largest level of the first layer, and every frame.
