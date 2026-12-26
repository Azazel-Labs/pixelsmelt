# Performance

How long pixelsmelt takes to read an image, against another crate that reads the same one. Anyone can run it, by hand on
GitHub as the Bench workflow or with `cargo run --release --manifest-path bench/Cargo.toml`.

These are from [one run](https://github.com/Azazel-Labs/pixelsmelt/actions/runs/51959124782) on 2026-12-26, on a GitHub
runner with Linux. Runners are shared, so a few percent either way means nothing. The photo and the interface are made
by the bench, not real files, and a last column over 1 means pixelsmelt is faster.

| What | Against | Theirs | pixelsmelt | Theirs / pixelsmelt |
| --- | --- | --- | --- | --- |
| GIF, photo | gif 0.14 | 11.18 ms | 4.51 ms | 2.48 |
| GIF, interface | gif 0.14 | 7.22 ms | 1.18 ms | 6.09 |
| GIF, 12 frames of 480 by 270 | image 0.25 | 33.15 ms | 4.47 ms | 7.41 |
| BMP, photo | image 0.25 | 5.45 ms | 1.59 ms | 3.42 |
| BMP, interface | image 0.25 | 5.46 ms | 1.59 ms | 3.42 |
| TIFF, photo | image 0.25 | 0.84 ms | 0.65 ms | 1.31 |
| TIFF, interface | image 0.25 | 0.89 ms | 0.67 ms | 1.32 |
| TGA, photo | image 0.25 | 5.89 ms | 5.78 ms | 1.02 |
| TGA, interface | image 0.25 | 10.35 ms | 8.91 ms | 1.16 |
| PNG, photo | image 0.25 | 15.57 ms | 15.65 ms | 0.99 |
| PNG, interface | image 0.25 | 1.95 ms | 1.95 ms | 1.00 |
| JPEG, photo | image 0.25 | 4.32 ms | 4.41 ms | 0.98 |
| JPEG, interface | image 0.25 | 3.96 ms | 4.14 ms | 0.96 |
| WebP, photo | image 0.25 | 28.53 ms | 27.30 ms | 1.05 |
| WebP, interface | image 0.25 | 3.45 ms | 3.41 ms | 1.01 |
| QOI, photo | image 0.25 | 11.96 ms | 11.84 ms | 1.01 |
| QOI, interface | image 0.25 | 0.81 ms | 0.85 ms | 0.95 |
| BC7, 1024 by 1024 | texture2ddecoder 0.1 | 43.43 ms | 9.65 ms | 4.50 |
| ETC2 RGBA, 1024 by 1024 | texture2ddecoder 0.1 | 12.04 ms | 6.04 ms | 2.00 |
| BC1, 1024 by 1024 | texture2ddecoder 0.1 | 1.67 ms | 1.66 ms | 1.00 |
| BC3, 1024 by 1024 | texture2ddecoder 0.1 | 2.44 ms | 2.96 ms | 0.82 |
| KTX2, 1 MiB of BC7 with Zstandard | zstd, in C | 2.27 ms | 11.10 ms | 0.20 |
| The same, with its fields split | zstd, in C, without joining them | 2.56 ms | 13.89 ms | 0.18 |

PNG, JPEG and WebP are the same decoders underneath as `image` uses, so they come out even.

## Where it's slower

- **Zstandard.** A KTX2 compressed with it takes about five times as long as C's zstd does. That's the price of having no
  C in it, and so of working in a browser. The splitting that makes such files smaller adds about a quarter to it.
- **BC3**, by about a fifth.
