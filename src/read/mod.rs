//! A reader for each kind of file.
//!
//! Each is one function, `plan`, which reads a file's headers and says what the image is, with a closure that reads
//! the pixels. `load.rs` calls both, checks the size in between, and does what every image needs after. What readers
//! must agree on is in `docs/consistency.md`.
#![allow(dead_code, reason = "which of these are used depends on the features")]

use std::sync::Arc;
use std::time::Duration;

use crate::bytes::{self, some};
use crate::error::Result;
use crate::load::{Options, Pixels, Plan};
use crate::{Kind, Shape};

#[cfg(feature = "astc")]
mod astc;
#[cfg(feature = "bmp")]
mod bmp;
#[cfg(any(feature = "gif", feature = "png"))]
mod compose;
#[cfg(feature = "cube")]
mod cube;
#[cfg(feature = "dds")]
mod dds;
#[cfg(feature = "gif")]
mod gif;
#[cfg(feature = "hdr")]
mod hdr;
#[cfg(feature = "ico")]
mod ico;
#[cfg(feature = "jpeg")]
mod jpeg;
#[cfg(feature = "ktx")]
mod ktx;
#[cfg(feature = "ktx2")]
pub(crate) mod ktx2;
#[cfg(any(feature = "gif", feature = "tiff"))]
mod lzw;
#[cfg(feature = "pcx")]
mod pcx;
#[cfg(feature = "png")]
mod png;
#[cfg(feature = "pnm")]
mod pnm;
#[cfg(feature = "psd")]
mod psd;
#[cfg(feature = "pvr")]
mod pvr;
#[cfg(feature = "qoi")]
mod qoi;
pub(crate) mod texture;
#[cfg(feature = "tga")]
mod tga;
#[cfg(feature = "tiff")]
mod tiff;
#[cfg(feature = "vtf")]
mod vtf;
#[cfg(feature = "webp")]
mod webp;

/// What a file of a kind is, and how to read it.
#[allow(unused_variables, reason = "with no features there's nothing to read")]
pub(crate) fn plan(kind: Kind, b: &[u8], options: Options) -> Result<Plan<'_>> {
    macro_rules! readers {
        ($($kind:ident $module:ident $feature:literal,)*) => {
            match kind {
                $(
                    #[cfg(feature = $feature)]
                    Kind::$kind => $module::plan(b, options),
                )*
                #[allow(unreachable_patterns, reason = "not with every feature on")]
                _ => Err(crate::load::disabled(kind)),
            }
        };
    }
    readers! {
        Png png "png",
        Jpeg jpeg "jpeg",
        Gif gif "gif",
        WebP webp "webp",
        Bmp bmp "bmp",
        Tga tga "tga",
        Qoi qoi "qoi",
        Tiff tiff "tiff",
        Psd psd "psd",
        Pnm pnm "pnm",
        Hdr hdr "hdr",
        Pcx pcx "pcx",
        Ico ico "ico",
        Dds dds "dds",
        Ktx ktx "ktx",
        Ktx2 ktx2 "ktx2",
        Pvr pvr "pvr",
        Vtf vtf "vtf",
        Astc astc "astc",
        Cube cube "cube",
    }
}

/// An animation drawn a frame at a time on one canvas, which is zero to begin with.
pub(crate) trait Reel: Send + Sync {
    /// Draws the next frame over what's there, as the frame before left it. Whether all of it was in the file: once
    /// that has ended or gone wrong, the last frame there was stays. An error when there never was one.
    fn draw(&mut self, canvas: &mut [u8]) -> Result<bool>;

    /// The last frame up to `n` that needs none before it, as far as can be told without drawing it.
    fn fresh(&self, _n: u32) -> u32 {
        0
    }

    /// Makes frame `n` the next, on a canvas that's zero again. It's one that [`fresh`](Self::fresh) gave, or 0.
    fn jump(&mut self, n: u32) -> Result<()>;
}

/// The frames of a file one at a time, for the kinds that store them as changes to the one before.
#[allow(unused_variables, reason = "with no features there's nothing to read")]
pub(crate) fn reel(kind: Kind, bytes: &Arc<[u8]>, options: Options) -> Option<Result<Box<dyn Reel>>> {
    match kind {
        #[cfg(feature = "gif")]
        Kind::Gif => Some(gif::reel(Arc::clone(bytes), options)),
        #[cfg(feature = "png")]
        Kind::Png => Some(png::reel(Arc::clone(bytes), options)),
        #[cfg(feature = "webp")]
        Kind::WebP => Some(webp::reel(Arc::clone(bytes), options)),
        _ => None,
    }
}

/// How long a frame is shown when its file says `ms`. Browsers take 10 milliseconds or less for a tenth of a second,
/// as files that say so were never meant to be seen that fast, and so does this.
fn delay(ms: u64) -> Duration {
    Duration::from_millis(if ms <= 10 { 100 } else { ms })
}

/// Plain pixels that a file has as they are, or changes in place: `need` bytes at `at`, and whether they were all
/// there.
fn raw(b: &[u8], at: usize, need: usize) -> Result<Pixels> {
    let mut data = some(b, at, need).to_vec();
    let whole = bytes::fill(&mut data, need)?;
    Ok(Pixels { data, whole })
}

/// Levels a file says it has, held to what an image of its size can. Writers that count one too many are common.
fn levels(shape: &Shape, said: u32) -> u32 {
    said.clamp(1, shape.full_levels().max(1))
}

/// Each of `n` numbers of `bits` bits, up to 8, the first in the highest bits.
fn numbers(row: &[u8], bits: u32, n: usize, mut each: impl FnMut(u8)) {
    if bits == 8 {
        row[..n].iter().for_each(|&i| each(i));
        return;
    }
    let per = 8 / bits as usize;
    for x in 0..n {
        let shift = 8 - bits as usize * (x % per + 1);
        each(row[x / per] >> shift & (0xFF >> (8 - bits)));
    }
}

/// The orientation of a picture whose rows go left, or start at the bottom.
fn orientation(left: bool, up: bool) -> u8 {
    match (left, up) {
        (false, false) => 1,
        (true, false) => 2,
        (true, true) => 3,
        (false, true) => 4,
    }
}
