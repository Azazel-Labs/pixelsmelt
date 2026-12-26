//! Writing PNG and APNG.

use png::{BitDepth, ColorType, Encoder};

use crate::error::Result;
use crate::{Alpha, Channels, Error, ErrorKind, Format, Image, Part, Sample, Transfer};

impl Image {
    /// The image as a PNG file, or an animated one when it has more than one frame.
    ///
    /// It's a way to look at an image, and has only what a PNG can: the largest level of the first layer, face and
    /// slice. 8- and 16-bit pixels are written as they are, and anything else as [`to_rgba8`](Self::to_rgba8) makes it.
    /// Alpha is written straight, as PNG says it must be.
    ///
    /// # Errors
    ///
    /// [`Invalid`](crate::ErrorKind::Invalid) for a size PNG can't have.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let shape = self.shape();
        // Only what's written is worth converting.
        let frames: Vec<Self> = (0..shape.frames)
            .filter_map(|frame| {
                self.picture(Part {
                    frame,
                    ..Part::default()
                })
            })
            .map(|mut p| {
                p.data.truncate(p.data.len() / p.info.shape.depth as usize);
                p.info.shape.depth = 1;
                let p = p.decompress().unpremultiply();
                match p.format() {
                    Format::Plain(Channels::Rg, _) => p.to_rgba8(),
                    Format::Plain(_, Sample::U8 | Sample::U16) => p,
                    _ => p.to_rgba8(),
                }
            })
            .collect();
        let first = &frames[0];
        let Format::Plain(channels, sample) = first.format() else {
            return Err(Error::new(ErrorKind::Unsupported, "blocks that weren't decompressed"));
        };
        let mut out = Vec::new();
        let mut info = png::Info::with_size(first.width(), first.height());
        // Alpha that isn't to be used is left out, not written for someone to use.
        let drop = channels.has_alpha() && first.info.alpha == Alpha::Opaque;
        (info.color_type, info.bit_depth) = (
            match (channels, drop) {
                (Channels::Gray, _) | (Channels::GrayAlpha, true) => ColorType::Grayscale,
                (Channels::GrayAlpha, false) => ColorType::GrayscaleAlpha,
                (Channels::Rgba, false) => ColorType::Rgba,
                _ => ColorType::Rgb,
            },
            if sample == Sample::U16 {
                BitDepth::Sixteen
            } else {
                BitDepth::Eight
            },
        );
        let color = &first.info.color;
        info.icc_profile = color.icc.clone().map(Into::into);
        let mut encoder = Encoder::with_info(&mut out, info).map_err(error)?;
        if color.icc.is_none() {
            match color.transfer {
                Transfer::Srgb if color.declared => {
                    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
                }
                Transfer::Linear => encoder.set_source_gamma(png::ScaledFloat::new(1.0)),
                Transfer::Gamma(g) if g > 0.0 => encoder.set_source_gamma(png::ScaledFloat::new(1.0 / g)),
                _ => {}
            }
        }
        let animation = self.info().animation.as_ref();
        if let Some(a) = animation {
            encoder
                .set_animated(shape.frames, a.plays.map_or(0, std::num::NonZeroU32::get))
                .map_err(error)?;
        }
        let mut writer = encoder.write_header().map_err(error)?;
        for (i, frame) in frames.iter().enumerate() {
            if let Some(delay) = animation.and_then(|a| a.delays.get(i)) {
                // As exact as 16 bits over 16 bits can be.
                let ms = delay.as_millis();
                let (n, per) = if ms <= 65535 {
                    (ms, 1000)
                } else {
                    (delay.as_secs().into(), 1)
                };
                writer.set_frame_delay(n.min(65535) as u16, per).map_err(error)?;
            }
            let mut data = frame.data.clone();
            if drop {
                let (pixel, keep) = (
                    channels.count() * sample.bytes(),
                    (channels.count() - 1) * sample.bytes(),
                );
                data = data.chunks_exact(pixel).flat_map(|p| &p[..keep]).copied().collect();
            }
            if sample == Sample::U16 {
                crate::bytes::be16_to_native(&mut data);
            }
            writer.write_image_data(&data).map_err(error)?;
        }
        writer.finish().map_err(error)?;
        Ok(out)
    }
}

fn error(e: png::EncodingError) -> Error {
    Error::caused(ErrorKind::Invalid, "writing a PNG", e)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;
    use std::time::Duration;

    use super::*;
    use crate::{Animation, Block, Info, Shape};

    #[test]
    fn there_and_back() {
        for channels in [Channels::Gray, Channels::GrayAlpha, Channels::Rgb, Channels::Rgba] {
            for sample in [Sample::U8, Sample::U16] {
                let format = Format::Plain(channels, sample);
                let mut info = Info::new(
                    format,
                    Shape {
                        frames: 3,
                        ..Shape::flat(4, 2)
                    },
                );
                info.animation = Some(Animation {
                    delays: [20, 30, 100_000].map(Duration::from_millis).to_vec(),
                    plays: NonZeroU32::new(2),
                    declared: true,
                });
                let data: Vec<u8> = (0..info.bytes()).map(|i| (i * 37) as u8).collect();
                let image = Image::new(info, data).unwrap();
                let back = crate::read(&image.to_png().unwrap(), "").unwrap();
                assert_eq!(back.info().animation, image.info().animation);
                // Frames are always read as RGBA.
                let want = image.convert(Format::Plain(Channels::Rgba, sample)).unwrap();
                assert!(back.data() == want.data(), "{format}");
            }
        }
    }

    #[test]
    fn anything_can_be_looked_at() {
        let mut info = Info::new(
            Format::Block(Block::Bc1),
            Shape {
                depth: 2,
                levels: 2,
                ..Shape::flat(4, 4)
            },
        );
        info.alpha = Alpha::Opaque;
        let image = Image::new(info, vec![0; 24]).unwrap();
        let back = crate::read(&image.to_png().unwrap(), "").unwrap();
        assert_eq!((back.shape(), back.format()), (Shape::flat(4, 4), Format::RGB8));
    }
}
