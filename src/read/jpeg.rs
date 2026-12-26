//! JPEG, through `zune-jpeg`: gray stays gray, and every other kind of color comes out as RGB.

use zune_jpeg::JpegDecoder;
use zune_jpeg::errors::DecodeErrors;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::bytes::{can_make, size};
use crate::error::Result;
use crate::load::{Options, Pixels, Plan};
use crate::{Color, Error, ErrorKind, Format, Info, Shape};

pub(super) fn plan(b: &[u8], _: Options) -> Result<Plan<'_>> {
    let options = |out| {
        DecoderOptions::default()
            .jpeg_set_out_colorspace(out)
            .set_max_width(65535)
            .set_max_height(65535)
    };
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(b), options(ColorSpace::RGB));
    decoder.decode_headers().map_err(error)?;
    let Some(head) = decoder.info() else {
        return Err(Error::short());
    };
    let input = decoder.input_colorspace();
    let format = if input == Some(ColorSpace::Luma) {
        decoder.set_options(options(ColorSpace::Luma));
        Format::GRAY8
    } else {
        Format::RGB8
    };
    let shape = Shape::flat(head.width.into(), head.height.into());
    let mut info = Info::new(format, shape).stored(match input {
        Some(ColorSpace::Luma) => "gray",
        Some(ColorSpace::RGB) => "RGB",
        Some(ColorSpace::CMYK) => "CMYK",
        Some(ColorSpace::YCCK) => "YCCK",
        _ => "YCbCr",
    });
    info.color = Color::srgb();
    info.color.icc = decoder.icc_profile();
    info.color.declared = info.color.icc.is_some();
    info.orientation = decoder.exif().map_or(1, |e| crate::orient::of_exif(e));
    let whole = ends(b);
    Ok(Plan::new(info, move |want| {
        let need = size(want.bytes(format));
        // A bit a block is as little as there can be.
        can_make(need, b.len(), 2048)?;
        let mut data = vec![0; need];
        decoder.decode_into(&mut data).map_err(error)?;
        Ok(Pixels { data, whole })
    }))
}

/// Whether the file has the marker that ends it. The decoder fills in what's missing and doesn't say.
fn ends(b: &[u8]) -> bool {
    let last = |marker| b.windows(2).rposition(|w| w == [0xFF, marker]);
    // A thumbnail has an end of its own, before the picture starts.
    last(0xD9).is_some_and(|end| last(0xDA).is_none_or(|start| start < end))
}

fn error(e: DecodeErrors) -> Error {
    let kind = match &e {
        DecodeErrors::ExhaustedData => return Error::short(),
        DecodeErrors::Unsupported(_) => ErrorKind::Unsupported,
        DecodeErrors::ZeroError => ErrorKind::Empty,
        _ => ErrorKind::Corrupt,
    };
    Error::new(kind, format!("{e:?}"))
}
