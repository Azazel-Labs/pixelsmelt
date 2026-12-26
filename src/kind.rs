//! The kinds of image file: [`Kind`], told by a file's bytes or its extension.

use std::fmt;

/// A kind of image file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Kind {
    /// PNG, and APNG.
    Png,
    /// JPEG.
    Jpeg,
    /// GIF.
    Gif,
    /// WebP.
    WebP,
    /// Windows and OS/2 bitmaps.
    Bmp,
    /// Truevision TGA.
    Tga,
    /// QOI.
    Qoi,
    /// TIFF.
    Tiff,
    /// Photoshop documents.
    Psd,
    /// Netpbm: PBM, PGM, PPM, PAM and PFM.
    Pnm,
    /// Radiance HDR.
    Hdr,
    /// PCX.
    Pcx,
    /// Windows icons and cursors.
    Ico,
    /// `DirectDraw` Surface.
    Dds,
    /// KTX 1.
    Ktx,
    /// KTX 2.
    Ktx2,
    /// `PowerVR` textures.
    Pvr,
    /// Valve Texture Format.
    Vtf,
    /// ASTC encoder files.
    Astc,
    /// `.cube` color lookup tables.
    Cube,
}

/// What each kind is called, its extensions, and the Cargo feature that reads it.
const ALL: [(Kind, &str, &[&str], &str); 20] = [
    (Kind::Png, "PNG", &["png", "apng"], "png"),
    (Kind::Jpeg, "JPEG", &["jpg", "jpeg", "jpe", "jfif"], "jpeg"),
    (Kind::Gif, "GIF", &["gif"], "gif"),
    (Kind::WebP, "WebP", &["webp"], "webp"),
    (Kind::Bmp, "BMP", &["bmp", "dib"], "bmp"),
    (Kind::Tga, "TGA", &["tga", "icb", "vda", "vst"], "tga"),
    (Kind::Qoi, "QOI", &["qoi"], "qoi"),
    (Kind::Tiff, "TIFF", &["tif", "tiff"], "tiff"),
    (Kind::Psd, "PSD", &["psd", "psb"], "psd"),
    (Kind::Pnm, "PNM", &["pnm", "pbm", "pgm", "ppm", "pam", "pfm"], "pnm"),
    (Kind::Hdr, "Radiance HDR", &["hdr", "rgbe", "pic"], "hdr"),
    (Kind::Pcx, "PCX", &["pcx"], "pcx"),
    (Kind::Ico, "ICO", &["ico", "cur"], "ico"),
    (Kind::Dds, "DDS", &["dds"], "dds"),
    (Kind::Ktx, "KTX", &["ktx"], "ktx"),
    (Kind::Ktx2, "KTX2", &["ktx2"], "ktx2"),
    (Kind::Pvr, "PVR", &["pvr"], "pvr"),
    (Kind::Vtf, "VTF", &["vtf"], "vtf"),
    (Kind::Astc, "ASTC", &["astc"], "astc"),
    (Kind::Cube, "CUBE", &["cube"], "cube"),
];

impl Kind {
    /// Every kind there is a reader for, whether or not this build has it.
    pub fn all() -> impl Iterator<Item = Self> {
        ALL.iter().map(|k| k.0)
    }

    fn row(self) -> &'static (Kind, &'static str, &'static [&'static str], &'static str) {
        ALL.iter().find(|k| k.0 == self).unwrap_or(&ALL[0])
    }

    /// Its extensions, the usual one first, in lowercase without a dot.
    #[must_use]
    pub fn extensions(self) -> &'static [&'static str] {
        self.row().2
    }

    /// The Cargo feature that reads it.
    #[must_use]
    pub fn feature(self) -> &'static str {
        self.row().3
    }

    /// The kind files with this extension are (any case, without the dot).
    #[must_use]
    pub fn of_extension(extension: &str) -> Option<Self> {
        ALL.iter()
            .find(|k| k.2.iter().any(|e| e.eq_ignore_ascii_case(extension)))
            .map(|k| k.0)
    }

    /// The kind a file's first bytes (its first 128, or all of a shorter one) say it is. TGA and `.cube` files don't
    /// say, unless the bytes are a whole TGA file with a version 2 footer.
    #[must_use]
    pub fn of_bytes(b: &[u8]) -> Option<Self> {
        Some(match b {
            [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Self::Png,
            [0xFF, 0xD8, 0xFF, ..] => Self::Jpeg,
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Self::Gif,
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Self::WebP,
            [b'q', b'o', b'i', b'f', ..] => Self::Qoi,
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => Self::Tiff,
            [b'8', b'B', b'P', b'S', ..] => Self::Psd,
            [b'#', b'?', b'R', b'A', b'D', b'I', b'A', b'N', b'C', b'E', ..]
            | [b'#', b'?', b'R', b'G', b'B', b'E', ..] => Self::Hdr,
            [b'D', b'D', b'S', b' ', ..] => Self::Dds,
            [0xAB, b'K', b'T', b'X', b' ', b'1', b'1', 0xBB, ..] => Self::Ktx,
            [0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, ..] => Self::Ktx2,
            [b'P', b'V', b'R', 3, ..] => Self::Pvr,
            [b'V', b'T', b'F', 0, ..] => Self::Vtf,
            [0x13, 0xAB, 0xA1, 0x5C, ..] => Self::Astc,
            // PowerVR version 2 has its name at the end of its header.
            [52, 0, 0, 0, ..] if b.get(44..48) == Some(b"PVR!") => Self::Pvr,
            // A bitmap's header size, as "BM" alone starts plenty of text.
            [b'B', b'M', ..] if b.get(14..18).is_some_and(|h| matches!(h, [12..=124, 0, 0, 0])) => Self::Bmp,
            [b'P', b'1'..=b'7' | b'F' | b'f', b' ' | b'\t' | b'\r' | b'\n' | b'#', ..] => Self::Pnm,
            // An icon or cursor with at least one picture, whose reserved byte is zero.
            [0, 0, 1 | 2, 0, n, m, ..] if (*n, *m) != (0, 0) && b.get(9) == Some(&0) && b.len() >= 22 => Self::Ico,
            // Versions 0 to 5, run-length coded (or not), 1 to 8 bits a plane.
            [10, 0 | 2..=5, 0 | 1, 1 | 2 | 4 | 8, ..] if b.get(64) == Some(&0) => Self::Pcx,
            _ if b.ends_with(b"TRUEVISION-XFILE.\0") => Self::Tga,
            _ => return None,
        })
    }

    /// The kind a file is, by its bytes, or failing that by its name.
    #[must_use]
    pub fn of(bytes: &[u8], name: &str) -> Option<Self> {
        Self::of_bytes(bytes).or_else(|| {
            let extension = name.rsplit_once('.').map_or(name, |(_, e)| e);
            // Only the kinds that don't say what they are: anything else would have been told by its bytes.
            Self::of_extension(extension).filter(|k| matches!(k, Self::Tga | Self::Cube))
        })
    }
}

/// What a file is when it's an image of a kind there's no reader for.
pub(crate) fn unread(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x76, 0x2F, 0x31, 0x01, ..] => "OpenEXR",
        [0xFF, 0x0A, ..] | [0, 0, 0, 12, b'J', b'X', b'L', b' ', ..] => "JPEG XL",
        [0, 0, 0, 12, b'j', b'P', b' ', b' ', ..] | [0xFF, 0x4F, 0xFF, 0x51, ..] => "JPEG 2000",
        [_, _, _, _, b'f', b't', b'y', b'p', b'a', b'v', b'i', b'f' | b's', ..] => "AVIF",
        [_, _, _, _, b'f', b't', b'y', b'p', b'h' | b'm', ..] => "HEIF",
        [b'g', b'i', b'm', b'p', b' ', b'x', b'c', b'f', ..] => "GIMP",
        [_, _, _, _, 0xE0, 0xA5, ..] => "Aseprite",
        [b's', b'B', ..] => "Basis Universal",
        _ => return None,
    })
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.row().1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_listed_once() {
        for (i, k) in ALL.iter().enumerate() {
            assert_eq!(ALL.iter().position(|o| o.0 == k.0), Some(i));
            assert_eq!(Kind::of_extension(&k.2[0].to_uppercase()), Some(k.0));
        }
    }

    #[test]
    fn bytes_win_over_names() {
        assert_eq!(Kind::of(b"GIF89a", "a.png"), Some(Kind::Gif));
        assert_eq!(Kind::of(b"anything", "a.TGA"), Some(Kind::Tga));
        assert_eq!(Kind::of(b"anything", "a.png"), None);
        assert_eq!(Kind::of(b"BMW is a car maker", "cars.txt"), None);
        assert_eq!(Kind::of(b"", ""), None);
    }
}
