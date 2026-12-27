//! WebP, still and animated, through `image-webp`, which draws an animation's frames whole itself.

use std::io::Cursor;
use std::num::NonZeroU32;
use std::sync::Arc;

use image_webp::{DecodingError, LoopCount, WebPDecoder};

use super::{Reel, delay};
use crate::bytes::{Bytes, size};
use crate::error::Result;
use crate::load::{Options, Pixels, Plan};
use crate::{Animation, Color, Error, ErrorKind, Format, Info, Shape};

pub(super) fn plan(b: &[u8], options: Options) -> Result<Plan<'_>> {
    let mut decoder = open(Bytes::Lent(b), options)?;
    let (w, h) = decoder.dimensions();
    let mut shape = Shape::flat(w, h);
    let animated = decoder.is_animated();
    let mut delays = Vec::new();
    if animated {
        delays = read_delays(b);
        delays.truncate(decoder.num_frames() as usize);
        shape.frames = (delays.len() as u32).max(1);
    }
    let format = if decoder.has_alpha() {
        Format::RGBA8
    } else {
        Format::RGB8
    };
    let mut info = Info::new(format, shape).stored(match (animated, animated || decoder.is_lossy()) {
        (true, _) => "WebP frames",
        (_, true) => "lossy",
        _ => "lossless",
    });
    // The format says its colors are sRGB when it says nothing else.
    info.color = Color::srgb().declared();
    info.color.icc = decoder.icc_profile().map_err(error)?;
    info.orientation = decoder
        .exif_metadata()
        .map_err(error)?
        .map_or(1, |e| crate::orient::of_exif(&e));
    if shape.frames > 1 {
        info.animation = Some(Animation {
            delays,
            plays: match decoder.loop_count() {
                LoopCount::Forever => None,
                LoopCount::Times(n) => Some(NonZeroU32::from(n)),
            },
            declared: true,
        });
    }
    Ok(Plan::new(info, move |want| {
        let mut data = vec![0; size(want.bytes(format))];
        if !animated {
            decoder.read_image(&mut data).map_err(error)?;
            return Ok(Pixels { data, whole: true });
        }
        let one = data.len() / want.frames as usize;
        for i in 0..want.frames as usize {
            let (before, rest) = data.split_at_mut(i * one);
            match decoder.read_frame(&mut rest[..one]) {
                Ok(_) => {}
                Err(e) if i == 0 => return Err(error(e)),
                Err(_) => {
                    // The last frame there was stays up.
                    for frame in rest.chunks_exact_mut(one) {
                        frame.copy_from_slice(&before[(i - 1) * one..]);
                    }
                    return Ok(Pixels { data, whole: false });
                }
            }
        }
        Ok(Pixels { data, whole: true })
    }))
}

fn open(b: Bytes<'_>, options: Options) -> Result<WebPDecoder<Cursor<Bytes<'_>>>> {
    let mut decoder = WebPDecoder::new(Cursor::new(b)).map_err(error)?;
    decoder.set_memory_limit(size(options.max_bytes));
    Ok(decoder)
}

/// The frames of a file, one after another. The decoder has a canvas of its own that they're drawn on.
struct Film {
    decoder: WebPDecoder<Cursor<Bytes<'static>>>,
    /// Whether there has been a frame, and whether there'll be no more.
    begun: bool,
    ended: bool,
}

pub(super) fn reel(bytes: Arc<[u8]>, options: Options) -> Result<Box<dyn Reel>> {
    Ok(Box::new(Film {
        decoder: open(Bytes::Shared(bytes), options)?,
        begun: false,
        ended: false,
    }))
}

impl Reel for Film {
    fn draw(&mut self, canvas: &mut [u8]) -> Result<bool> {
        if self.ended {
            return Ok(false);
        }
        match self.decoder.read_frame(canvas) {
            Ok(_) => {
                self.begun = true;
                Ok(true)
            }
            Err(e) if !self.begun => Err(error(e)),
            Err(_) => {
                self.ended = true;
                Ok(false)
            }
        }
    }

    fn jump(&mut self, _: u32) -> Result<()> {
        self.decoder.reset_animation();
        (self.begun, self.ended) = (false, false);
        Ok(())
    }
}

/// How long each frame is shown, which the decoder only says as it reads one.
fn read_delays(b: &[u8]) -> Vec<std::time::Duration> {
    let mut out = Vec::new();
    let mut rest = b.get(12..).unwrap_or_default();
    while let Some((head, after)) = rest.split_first_chunk::<8>() {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if &head[..4] == b"ANMF"
            && let Some(&[lo, mid, hi]) = after.get(12..15)
        {
            out.push(delay(u64::from(u32::from_le_bytes([lo, mid, hi, 0]))));
        }
        rest = after.get(len.saturating_add(len % 2)..).unwrap_or_default();
    }
    out
}

fn error(e: DecodingError) -> Error {
    let kind = match &e {
        DecodingError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Error::short(),
        DecodingError::MemoryLimitExceeded | DecodingError::ImageTooLarge => ErrorKind::LimitExceeded,
        DecodingError::UnsupportedFeature(_) => ErrorKind::Unsupported,
        _ => ErrorKind::Corrupt,
    };
    Error::new(kind, e.to_string())
}
