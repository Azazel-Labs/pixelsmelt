//! PNG and APNG, through the `png` crate, which reads real pictures faster than anything of ours did.
//!
//! The crate gives an animation's frames as the file has them; they're drawn whole here.

use std::io::Cursor;
use std::num::NonZeroU32;

use png::{BitDepth, BlendOp, ColorType, Decoder, DecodingError, DisposeOp, Reader, Transformations};

use super::compose::{After, Canvas, Rect};
use super::delay;
use crate::bytes::{be16_to_native, can_make, size};
use crate::error::Result;
use crate::load::{Options, Pixels, Plan};
use crate::{Animation, Channels, Color, Error, ErrorKind, Format, Info, Primaries, Sample, Shape, Transfer};

/// What the chunks say of an animation: each frame's delay, and whether the picture that programs without animation
/// show is its first frame.
#[derive(Default)]
struct Timing {
    delays: Vec<std::time::Duration>,
    default_is_first: bool,
}

pub(super) fn plan(b: &[u8], options: Options) -> Result<Plan<'_>> {
    let mut decoder = Decoder::new(Cursor::new(b));
    // Gray of less than 8 bits, palettes and the color that stands for clear all become 8-bit channels.
    decoder.set_transformations(Transformations::EXPAND);
    decoder.set_limits(png::Limits {
        bytes: size(options.max_bytes),
    });
    let reader = decoder.read_info().map_err(error)?;
    let head = reader.info();

    let (color, depth) = reader.output_color_type();
    let sample = if depth == BitDepth::Sixteen {
        Sample::U16
    } else {
        Sample::U8
    };
    let mut channels = match color {
        ColorType::Grayscale => Channels::Gray,
        ColorType::GrayscaleAlpha => Channels::GrayAlpha,
        ColorType::Rgb => Channels::Rgb,
        _ => Channels::Rgba,
    };
    let mut shape = Shape::flat(head.width, head.height);
    let mut timing = Timing::default();
    if let Some(control) = head.animation_control {
        timing = read_timing(b);
        timing.delays.truncate(control.num_frames as usize);
        shape.frames = (timing.delays.len() as u32).max(1);
    }
    let animated = shape.frames > 1;
    if animated {
        // Frames that cover only part of the canvas leave the rest clear.
        channels = Channels::Rgba;
    }
    let bits = head.bit_depth as u8;
    let mut info = Info::new(Format::Plain(channels, sample), shape).stored(match head.color_type {
        ColorType::Indexed => format!("{bits}-bit palette"),
        ColorType::Grayscale => format!("{bits}-bit gray"),
        ColorType::GrayscaleAlpha => format!("{bits}-bit gray+alpha"),
        ColorType::Rgb => format!("{bits}-bit RGB"),
        ColorType::Rgba => format!("{bits}-bit RGBA"),
    });
    info.color = color_of(head);
    info.orientation = head.exif_metadata.as_ref().map_or(1, |e| crate::orient::of_exif(e));
    if animated {
        info.animation = Some(Animation {
            delays: timing.delays.clone(),
            plays: head.animation_control.and_then(|c| NonZeroU32::new(c.num_plays)),
            declared: true,
        });
    }
    // The bytes the file must hold, which deflate makes at most 1032 of from each.
    let stored = size(u64::from(head.height)).saturating_mul(head.raw_row_length());
    let len = b.len();
    Ok(Plan::new(info, move |want| {
        can_make(stored, len, 1032)?;
        if animated {
            frames(reader, want, sample, timing.default_is_first)
        } else {
            still(reader, want, Format::Plain(channels, sample))
        }
    }))
}

fn error(e: DecodingError) -> Error {
    let kind = match &e {
        DecodingError::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Error::short(),
        DecodingError::LimitsExceeded => ErrorKind::LimitExceeded,
        _ => ErrorKind::Corrupt,
    };
    Error::new(kind, e.to_string())
}

/// Walks the chunks for what the decoder only says once it reaches each frame.
fn read_timing(b: &[u8]) -> Timing {
    let mut out = Timing::default();
    let mut pending = None;
    let mut rest = b.get(8..).unwrap_or_default();
    while let Some((head, after)) = rest.split_first_chunk::<8>() {
        let len = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let body = &after[..after.len().min(len)];
        match &head[4..] {
            b"fcTL" if body.len() >= 24 => {
                let of = |at: usize| u64::from(u16::from_be_bytes([body[at], body[at + 1]]));
                // A denominator of 0 means hundredths.
                let per = if of(22) == 0 { 100 } else { of(22) };
                pending = Some(delay(of(20) * 1000 / per));
            }
            b"IDAT" if out.delays.is_empty() => {
                if let Some(d) = pending.take() {
                    out.default_is_first = true;
                    out.delays.push(d);
                }
            }
            // A frame counts once any of its pixels are there.
            b"fdAT" => out.delays.extend(pending.take()),
            b"IEND" => break,
            _ => {}
        }
        rest = after.get(len.saturating_add(4)..).unwrap_or_default();
    }
    out
}

/// What the file says its colors are, the most exact way it has of saying so first.
fn color_of(head: &png::Info<'_>) -> Color {
    let mut color = Color::srgb();
    color.icc = head.icc_profile.as_ref().map(|p| p.to_vec());
    if let Some(c) = head.coding_independent_code_points {
        color.primaries = match c.color_primaries {
            1 => Primaries::Bt709,
            9 => Primaries::Bt2020,
            12 => Primaries::DisplayP3,
            _ => Primaries::Other,
        };
        color.transfer = match c.transfer_function {
            4 => Transfer::Gamma(2.2),
            5 => Transfer::Gamma(2.8),
            8 => Transfer::Linear,
            16 => Transfer::Pq,
            18 => Transfer::Hlg,
            _ => Transfer::Srgb,
        };
        return color.declared();
    }
    if color.icc.is_some() || head.srgb.is_some() {
        return color.declared();
    }
    if let Some(gamma) = head.gama_chunk {
        let g = gamma.into_value();
        color.transfer = if (g - 0.45455).abs() < 0.001 {
            Transfer::Srgb
        } else if (g - 1.0).abs() < 0.001 {
            Transfer::Linear
        } else if g > 0.0 {
            Transfer::Gamma(1.0 / g)
        } else {
            return color;
        };
        color.declared = true;
    }
    if let Some(c) = head.chrm_chunk {
        let near = |a: (png::ScaledFloat, png::ScaledFloat), x: f32, y: f32| {
            (a.0.into_value() - x).abs() < 0.002 && (a.1.into_value() - y).abs() < 0.002
        };
        color.primaries = if near(c.red, 0.64, 0.33) && near(c.green, 0.3, 0.6) && near(c.blue, 0.15, 0.06) {
            Primaries::Bt709
        } else if near(c.red, 0.68, 0.32) && near(c.green, 0.265, 0.69) && near(c.blue, 0.15, 0.06) {
            Primaries::DisplayP3
        } else if near(c.red, 0.64, 0.33) && near(c.green, 0.21, 0.71) && near(c.blue, 0.15, 0.06) {
            Primaries::AdobeRgb
        } else {
            Primaries::Other
        };
    }
    color
}

fn still(mut reader: Reader<Cursor<&[u8]>>, want: &Shape, format: Format) -> Result<Pixels> {
    let mut data = vec![0; size(want.bytes(format))];
    // Rows read before anything went wrong are kept.
    let whole = match reader.next_frame(&mut data) {
        Ok(_) => true,
        Err(DecodingError::LimitsExceeded) => return Err(error(DecodingError::LimitsExceeded)),
        Err(e) if data.iter().all(|&b| b == 0) => return Err(error(e)),
        Err(_) => false,
    };
    if format.unit_bytes() > 4 || matches!(format, Format::Plain(_, Sample::U16)) {
        be16_to_native(&mut data);
    }
    Ok(Pixels { data, whole })
}

fn frames(mut reader: Reader<Cursor<&[u8]>>, want: &Shape, sample: Sample, default_is_first: bool) -> Result<Pixels> {
    let (w, h) = (want.width as usize, want.height as usize);
    let (color, _) = reader.output_color_type();
    let from = color.samples() * sample.bytes();
    let to = 4 * sample.bytes();
    let mut data = vec![0; size(want.bytes(Format::Plain(Channels::Rgba, sample)))];
    let mut one = vec![
        0;
        reader
            .output_buffer_size()
            .ok_or_else(|| error(DecodingError::LimitsExceeded))?
    ];
    let laced = reader.info().interlaced;
    if !default_is_first {
        reader.next_frame(&mut one).map_err(error)?;
    }
    let mut canvas = Canvas::new(&mut data, w, h, to);
    for i in 0..want.frames {
        // A frame cut short is drawn as far as it goes.
        one.fill(0);
        let result = reader.next_frame(&mut one);
        let failed = result.is_err();
        if let Err(e) = result
            && i == 0
            && one.iter().all(|&b| b == 0)
        {
            return Err(error(e));
        }
        let Some(f) = reader.info().frame_control else { break };
        let (x, y, fw, fh) = (
            f.x_offset as usize,
            f.y_offset as usize,
            f.width as usize,
            f.height as usize,
        );
        // The decoder checks this.
        if failed && one.iter().all(|&b| b == 0) || x + fw > w || y + fh > h {
            canvas.hold();
            return Ok(Pixels { data, whole: false });
        }
        let after = match f.dispose_op {
            DisposeOp::None => After::Keep,
            DisposeOp::Background => After::Clear,
            DisposeOp::Previous => After::Restore,
        };
        let Some(out) = canvas.frame(Rect(x, y, fw, fh), after) else {
            break;
        };
        let across = if laced { w } else { fw } * from;
        let over = f.blend_op == BlendOp::Over;
        for (src, dst) in one
            .chunks_exact(across)
            .zip(out.chunks_exact_mut(w * to).skip(y))
            .take(fh)
        {
            let (src, dst) = (&src[..fw * from], &mut dst[x * to..(x + fw) * to]);
            if sample == Sample::U16 {
                draw16(color, src, dst, over);
            } else {
                draw8(color, src, dst, over);
            }
        }
        if failed {
            canvas.hold();
            return Ok(Pixels { data, whole: false });
        }
    }
    Ok(Pixels { data, whole: true })
}

/// Draws a row of 8-bit pixels of any kind onto RGBA.
fn draw8(color: ColorType, src: &[u8], dst: &mut [u8], over: bool) {
    let dst = dst.as_chunks_mut::<4>().0.iter_mut();
    match color {
        ColorType::Grayscale => dst.zip(src).for_each(|(o, &v)| *o = [v, v, v, 255]),
        ColorType::Rgb => dst
            .zip(src.as_chunks().0)
            .for_each(|(o, &[r, g, b])| *o = [r, g, b, 255]),
        ColorType::GrayscaleAlpha => {
            dst.zip(src.as_chunks().0)
                .for_each(|(o, &[v, a])| *o = put(*o, [v, v, v, a], over, 255));
        }
        _ => dst
            .zip(src.as_chunks().0)
            .for_each(|(o, &p)| *o = put(*o, p, over, 255)),
    }
}

/// The same for 16-bit pixels, which are big-endian in `src`.
fn draw16(color: ColorType, src: &[u8], dst: &mut [u8], over: bool) {
    let n = color.samples();
    let src = src.as_chunks::<2>().0;
    for (o, p) in dst
        .as_chunks_mut::<2>()
        .0
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(src.chunks_exact(n))
    {
        let v = |i: usize| u16::from_be_bytes(p[i]);
        let new = match n {
            1 => [v(0), v(0), v(0), 65535],
            2 => [v(0), v(0), v(0), v(1)],
            3 => [v(0), v(1), v(2), 65535],
            _ => [v(0), v(1), v(2), v(3)],
        };
        *o = put(o.map(u16::from_ne_bytes), new, over, 65535).map(u16::to_ne_bytes);
    }
}

/// `new` in place of `old`, or over it: alpha blending of colors that aren't multiplied by it.
#[inline]
fn put<T: Copy + Into<u64> + TryFrom<u64> + Default>(old: [T; 4], new: [T; 4], over: bool, max: u64) -> [T; 4] {
    let (a, b): (u64, u64) = (new[3].into(), old[3].into());
    if !over || a == max || b == 0 {
        return new;
    }
    if a == 0 {
        return old;
    }
    // How much of each there is, over max squared.
    let (fore, back) = (a * max, b * (max - a));
    let all = fore + back;
    let mut out = [T::default(); 4];
    for (o, (n, p)) in out.iter_mut().zip(new.into_iter().zip(old)).take(3) {
        let v = (n.into() * fore + p.into() * back + all / 2) / all;
        *o = T::try_from(v).unwrap_or_default();
    }
    out[3] = T::try_from((all + max / 2) / max).unwrap_or_default();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Part;

    #[test]
    fn blending() {
        let red = [255u8, 0, 0, 255];
        assert_eq!(put(red, [0, 0, 255, 128], false, 255), [0, 0, 255, 128]);
        assert_eq!(put(red, [0, 0, 255, 128], true, 255), [127, 0, 128, 255]);
        assert_eq!(put(red, [9, 9, 9, 0], true, 255), red);
        assert_eq!(put([0u8; 4], [1, 2, 3, 4], true, 255), [1, 2, 3, 4]);
        assert_eq!(
            put([65535u16, 0, 0, 65535], [0, 0, 65535, 32768], true, 65535),
            [32767, 0, 32768, 65535]
        );
    }

    /// Two frames of 4 by 1, the second one pixel over the first, after a picture that isn't in the animation when
    /// `apart`.
    fn animated(apart: bool, bits: BitDepth) -> Vec<u8> {
        let mut out = Vec::new();
        let wide = |v: &[u8]| match bits {
            BitDepth::Sixteen => v.iter().flat_map(|&v| [v, v]).collect(),
            _ => v.to_vec(),
        };
        {
            let mut e = png::Encoder::new(&mut out, 4, 1);
            e.set_color(ColorType::Rgba);
            e.set_depth(bits);
            e.set_animated(2, 5).unwrap();
            e.set_sep_def_img(apart).unwrap();
            e.set_frame_delay(1, 4).unwrap();
            let mut w = e.write_header().unwrap();
            if apart {
                w.write_image_data(&wide(&[9; 16])).unwrap();
            }
            w.write_image_data(&wide(&[1, 1, 1, 255].repeat(4))).unwrap();
            w.set_frame_dimension(1, 1).unwrap();
            w.set_frame_position(2, 0).unwrap();
            w.set_frame_delay(0, 1).unwrap();
            w.write_image_data(&wide(&[7, 7, 7, 255])).unwrap();
            w.finish().unwrap();
        }
        out
    }

    #[test]
    fn frames_are_whole_pictures() {
        for bits in [BitDepth::Eight, BitDepth::Sixteen] {
            for apart in [false, true] {
                let image = crate::read(&animated(apart, bits), "").unwrap().to_rgba8();
                assert_eq!(image.shape().frames, 2);
                let a = image.info().animation.clone().unwrap();
                assert_eq!(a.delays, [delay(250), delay(100)]);
                assert_eq!(a.plays, NonZeroU32::new(5));
                let reds = |frame| {
                    let v = image
                        .view(Part {
                            frame,
                            ..Part::default()
                        })
                        .unwrap();
                    v.data.iter().step_by(4).copied().collect::<Vec<_>>()
                };
                assert_eq!([reds(0), reds(1)], [[1, 1, 1, 1], [1, 1, 7, 1]], "{apart}");
            }
        }
    }

    #[test]
    fn a_file_cut_off_keeps_its_rows() {
        let mut file = Vec::new();
        let mut seed = 1u32;
        let rows: Vec<u8> = (0..64 * 64)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8 | 1
            })
            .collect();
        let mut e = png::Encoder::new(&mut file, 64, 64);
        e.set_color(ColorType::Grayscale);
        e.write_header().unwrap().write_image_data(&rows).unwrap();
        let image = crate::read(&file[..file.len() / 2], "").unwrap();
        assert!(!image.is_whole());
        assert_eq!(image.data()[..64], rows[..64]);
        assert_eq!(image.data()[63 * 64..], [0; 64]);
        assert_eq!(crate::read(&file[..40], "").unwrap_err().kind(), ErrorKind::Truncated);
    }
}
