//! Turning an image into another form: decompressed, in another format, premultiplied, or cut up.

use crate::error::{Result, bail, ensure};
use crate::{Alpha, Animation, Axis, Channels, Format, Image, Info, Part, Sample, Shape, Transfer, block, half};

/// How much of its alpha an image uses, from least to most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Transparency {
    /// Every pixel is opaque.
    Opaque,
    /// Every pixel is either opaque or fully clear, so it can be drawn without blending.
    Cutout,
    /// Some pixels are in between.
    Blended,
}

/// A pixel in between two formats: red, green, blue and alpha, 0 to 1 (or past it, for floats).
type Mid = [f32; 4];

/// Pixels converted at a time.
const RUN: usize = 128;

/// One number of a plain format, as bytes.
trait Number<const N: usize> {
    fn get(b: [u8; N]) -> f32;
    fn put(v: f32) -> [u8; N];
}

struct U8;
struct U16;
struct S8;
struct S16;
struct F16;
struct F32;

/// Casts of a float to an integer clamp, and make nothing of what isn't a number. Adding a half before one rounds.
impl Number<1> for U8 {
    fn get(b: [u8; 1]) -> f32 {
        f32::from(b[0]) / 255.0
    }
    fn put(v: f32) -> [u8; 1] {
        [(v * 255.0 + 0.5) as u8]
    }
}

impl Number<2> for U16 {
    fn get(b: [u8; 2]) -> f32 {
        f32::from(u16::from_ne_bytes(b)) / 65535.0
    }
    fn put(v: f32) -> [u8; 2] {
        ((v * 65535.0 + 0.5) as u16).to_ne_bytes()
    }
}

impl Number<1> for S8 {
    fn get(b: [u8; 1]) -> f32 {
        (f32::from(b[0].cast_signed()) / 127.0).max(-1.0)
    }
    fn put(v: f32) -> [u8; 1] {
        [((v.clamp(-1.0, 1.0) * 127.0).round() as i8).cast_unsigned()]
    }
}

impl Number<2> for S16 {
    fn get(b: [u8; 2]) -> f32 {
        (f32::from(i16::from_ne_bytes(b)) / 32767.0).max(-1.0)
    }
    fn put(v: f32) -> [u8; 2] {
        ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_ne_bytes()
    }
}

impl Number<2> for F16 {
    fn get(b: [u8; 2]) -> f32 {
        half::to_f32(u16::from_ne_bytes(b))
    }
    fn put(v: f32) -> [u8; 2] {
        half::from_f32(v).to_ne_bytes()
    }
}

impl Number<4> for F32 {
    fn get(b: [u8; 4]) -> f32 {
        f32::from_ne_bytes(b)
    }
    fn put(v: f32) -> [u8; 4] {
        v.to_ne_bytes()
    }
}

/// The numbers in some bytes.
fn get<const N: usize, T: Number<N>>(from: &[u8], to: &mut [f32]) {
    for (o, v) in to.iter_mut().zip(from.as_chunks().0) {
        *o = T::get(*v);
    }
}

fn put<const N: usize, T: Number<N>>(from: &[f32], to: &mut [u8]) {
    for (o, v) in to.as_chunks_mut().0.iter_mut().zip(from) {
        *o = T::put(*v);
    }
}

/// How bright a color looks, by BT.709.
fn luma([r, g, b, _]: Mid) -> f32 {
    // A gray stays exactly as it is.
    #[allow(clippy::float_cmp, reason = "it's whether they're the very same")]
    let gray = r == g && g == b;
    if gray { r } else { 0.2126 * r + 0.7152 * g + 0.0722 * b }
}

/// The numbers of a run of pixels, before they're put where a [`Mid`] has them or after.
///
/// Going through these makes a loop for each kind of number and one for each set of channels, instead of one for every
/// pair of the two. They're as quick and a fifth of the code.
type Numbers = [[f32; RUN]; 4];

/// Pixels of a format, as many as `to` has room for.
fn load(channels: Channels, sample: Sample, from: &[u8], to: &mut [Mid], numbers: &mut Numbers) {
    let rgba = channels == Channels::Rgba;
    let v = if rgba {
        to.as_flattened_mut()
    } else {
        &mut numbers.as_flattened_mut()[..to.len() * channels.count()]
    };
    match sample {
        Sample::U8 => get::<1, U8>(from, v),
        Sample::U16 => get::<2, U16>(from, v),
        Sample::S8 => get::<1, S8>(from, v),
        Sample::S16 => get::<2, S16>(from, v),
        Sample::F16 => get::<2, F16>(from, v),
        Sample::F32 => get::<4, F32>(from, v),
    }
    let v = numbers.as_flattened();
    match channels {
        Channels::Gray => spread(v, to, |[v]| [v, v, v, 1.0]),
        Channels::GrayAlpha => spread(v, to, |[v, a]| [v, v, v, a]),
        Channels::Rg => spread(v, to, |[r, g]| [r, g, 0.0, 1.0]),
        Channels::Rgb => spread(v, to, |[r, g, b]| [r, g, b, 1.0]),
        Channels::Rgba => {}
    }
}

fn spread<const N: usize>(from: &[f32], to: &mut [Mid], pixel: impl Fn([f32; N]) -> Mid) {
    for (o, v) in to.iter_mut().zip(from.as_chunks().0) {
        *o = pixel(*v);
    }
}

/// Pixels as a format has them.
fn store(channels: Channels, sample: Sample, from: &[Mid], to: &mut [u8], numbers: &mut Numbers) {
    let v = numbers.as_flattened_mut();
    match channels {
        Channels::Gray => gather(from, v, |m| [luma(m)]),
        Channels::GrayAlpha => gather(from, v, |m| [luma(m), m[3]]),
        Channels::Rg => gather(from, v, |[r, g, ..]| [r, g]),
        Channels::Rgb => gather(from, v, |[r, g, b, _]| [r, g, b]),
        Channels::Rgba => {}
    }
    let v = if channels == Channels::Rgba {
        from.as_flattened()
    } else {
        v
    };
    match sample {
        Sample::U8 => put::<1, U8>(v, to),
        Sample::U16 => put::<2, U16>(v, to),
        Sample::S8 => put::<1, S8>(v, to),
        Sample::S16 => put::<2, S16>(v, to),
        Sample::F16 => put::<2, F16>(v, to),
        Sample::F32 => put::<4, F32>(v, to),
    }
}

fn gather<const N: usize>(from: &[Mid], to: &mut [f32], numbers: impl Fn(Mid) -> [f32; N]) {
    for (o, m) in to.as_chunks_mut().0.iter_mut().zip(from) {
        *o = numbers(*m);
    }
}

/// Plain pixels in another plain format, each run of them changed by `change` in between.
fn plain(
    data: &[u8],
    (fc, fs): (Channels, Sample),
    (tc, ts): (Channels, Sample),
    mut change: impl FnMut(&mut [Mid]),
) -> Vec<u8> {
    let (from, to) = (fc.count() * fs.bytes(), tc.count() * ts.bytes());
    let mut out = vec![0; data.len() / from * to];
    let mut mid = [[0.0; 4]; RUN];
    let mut numbers = [[0.0; RUN]; 4];
    for (a, b) in data.chunks(RUN * from).zip(out.chunks_mut(RUN * to)) {
        let mid = &mut mid[..a.len() / from];
        load(fc, fs, a, mid, &mut numbers);
        change(mid);
        store(tc, ts, mid, b, &mut numbers);
    }
    out
}

/// 8-bit pixels of any channels as RGBA. The one conversion nearly everything needs, so it has its own code.
fn rgba8(channels: Channels, data: &[u8]) -> Vec<u8> {
    let mut out = vec![255; data.len() / channels.count() * 4];
    let px = out.as_chunks_mut::<4>().0.iter_mut();
    match channels {
        Channels::Gray => px.zip(data).for_each(|(o, &v)| *o = [v, v, v, 255]),
        Channels::GrayAlpha => px.zip(data.as_chunks().0).for_each(|(o, &[v, a])| *o = [v, v, v, a]),
        Channels::Rg => px.zip(data.as_chunks().0).for_each(|(o, &[r, g])| *o = [r, g, 0, 255]),
        Channels::Rgb => px
            .zip(data.as_chunks().0)
            .for_each(|(o, &[r, g, b])| *o = [r, g, b, 255]),
        Channels::Rgba => out.copy_from_slice(data),
    }
    out
}

/// Light as the sRGB curve stores it.
fn srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

impl Image {
    /// The same image in plain pixels: blocks decompressed, on the CPU, into the format [`Block::plain`] says. Plain
    /// images come back as they are.
    ///
    /// An image of blocks that's stored on its side couldn't be turned upright as it was read, so it is here.
    ///
    /// [`Block::plain`]: crate::Block::plain
    #[must_use]
    pub fn decompress(mut self) -> Self {
        let Format::Block(b) = self.info.format else {
            return self;
        };
        let (channels, sample) = b.plain();
        let format = Format::Plain(channels, sample);
        let mut data = vec![0; crate::bytes::size(self.info.shape.bytes(format))];
        let mut left = &mut data[..];
        for v in self.views() {
            let bytes = format.row_bytes(v.width) * v.height as usize;
            for z in v.data.chunks_exact(v.slice_bytes()) {
                let (out, rest) = left.split_at_mut(bytes);
                block::decompress(b, v.width, v.height, z, out);
                left = rest;
            }
        }
        self.data = data;
        self.info.format = format;
        if !self.info.upright {
            let o = self.info.orientation;
            self.data = crate::orient::turn(&self, o);
            self.info.upright = true;
            if o > 4 {
                let s = &mut self.info.shape;
                std::mem::swap(&mut s.width, &mut s.height);
            }
        }
        self
    }

    /// The same image in another plain format. Values keep their meaning: 255 becomes 65535 or 1.0. What the new
    /// format has no room for is clamped, gray is spread over red, green and blue, color becomes gray by how bright it
    /// looks, and alpha that wasn't there is 1. Neither the [transfer curve](Transfer) nor whether alpha is
    /// premultiplied changes.
    ///
    /// # Errors
    ///
    /// [`Unsupported`](crate::ErrorKind::Unsupported) for blocks: this crate doesn't compress into them. mipple does.
    pub fn convert(self, format: Format) -> Result<Self> {
        if format == self.info.format {
            return Ok(self);
        }
        let Format::Plain(tc, ts) = format else {
            bail!(Unsupported, "pixelsmelt doesn't compress images into blocks");
        };
        let mut image = self.decompress();
        let Format::Plain(fc, fs) = image.info.format else {
            return Ok(image);
        };
        if (fc, fs) != (tc, ts) {
            image.data = if (fs, ts, tc) == (Sample::U8, Sample::U8, Channels::Rgba) {
                rgba8(fc, &image.data)
            } else {
                plain(&image.data, (fc, fs), (tc, ts), |_| {})
            };
        }
        image.info.format = format;
        if !tc.has_alpha() {
            image.info.alpha = Alpha::Opaque;
        }
        Ok(image)
    }

    /// The image as 8-bit RGBA to look at, whatever it is: blocks decompressed, linear floats given the sRGB curve (and
    /// anything brighter than white cut to white), signed values moved from -1..1 to 0..1. Alpha that means nothing is
    /// 255. If it was premultiplied it still is, which [`Info::alpha`](crate::Info::alpha) says.
    #[must_use]
    pub fn to_rgba8(self) -> Self {
        let mut image = self.decompress();
        let Format::Plain(channels, sample) = image.info.format else {
            return image;
        };
        let opaque = !image.info.has_alpha();
        image.data = match sample {
            Sample::U8 if channels == Channels::Rgba => image.data,
            Sample::U8 => rgba8(channels, &image.data),
            _ => {
                let light = sample.is_float() && image.info.color.transfer == Transfer::Linear;
                let signed = matches!(sample, Sample::S8 | Sample::S16);
                // Red and green only: blue stays 0.
                let shown = if channels == Channels::Rg { 2 } else { 3 };
                if light {
                    image.info.color.transfer = Transfer::Srgb;
                }
                plain(&image.data, (channels, sample), (Channels::Rgba, Sample::U8), |run| {
                    for p in run {
                        for c in &mut p[..shown] {
                            if light {
                                *c = srgb(*c);
                            } else if signed {
                                *c = *c * 0.5 + 0.5;
                            }
                        }
                    }
                })
            }
        };
        if opaque && channels.has_alpha() {
            image.data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 255);
        }
        image.info.format = Format::RGBA8;
        image
    }

    /// The same image with its colors multiplied by alpha, if they weren't. Colors are multiplied as they're stored,
    /// which is what programs that blend without converting to light expect.
    #[must_use]
    pub fn premultiply(self) -> Self {
        self.weigh(Alpha::Straight, Alpha::Premultiplied, |c, a| c * a)
    }

    /// The same image with its colors divided by alpha, if they were multiplied. Clear pixels become black.
    #[must_use]
    pub fn unpremultiply(self) -> Self {
        self.weigh(
            Alpha::Premultiplied,
            Alpha::Straight,
            |c, a| if a > 0.0 { c / a } else { 0.0 },
        )
    }

    fn weigh(self, from: Alpha, to: Alpha, by: impl Fn(f32, f32) -> f32) -> Self {
        if self.info.alpha != from {
            return self;
        }
        let mut image = self.decompress();
        if let Format::Plain(c, s) = image.info.format {
            image.data = plain(&image.data, (c, s), (c, s), |run| {
                for p in run {
                    let a = p[3];
                    for c in &mut p[..3] {
                        *c = by(*c, a);
                    }
                }
            });
        }
        image.info.alpha = to;
        image
    }

    /// How much of its alpha it uses, by looking at every pixel of every part.
    #[must_use]
    pub fn transparency(&self) -> Transparency {
        if !self.info.has_alpha() || !self.info.format.has_alpha() {
            return Transparency::Opaque;
        }
        match self.info.format {
            Format::Block(b) => {
                let (_, sample) = b.plain();
                let mut pixels = Vec::new();
                self.views()
                    .flat_map(|v| v.data.chunks_exact(v.slice_bytes()).map(move |z| (v, z)))
                    .map(|(v, z)| {
                        pixels.resize(v.width as usize * v.height as usize * 4 * sample.bytes(), 0);
                        block::decompress(b, v.width, v.height, z, &mut pixels);
                        alpha_used(Channels::Rgba, sample, &pixels)
                    })
                    .max()
                    .unwrap_or(Transparency::Opaque)
            }
            Format::Plain(c, s) => alpha_used(c, s, &self.data),
        }
    }

    /// One piece of the image as an image of its own, or `None` for one it doesn't have.
    #[must_use]
    pub fn picture(&self, part: Part) -> Option<Self> {
        let v = self.view(part)?;
        let info = Info {
            shape: Shape::volume(v.width, v.height, v.depth),
            animation: None,
            ..self.info.clone()
        };
        Some(Self {
            info,
            data: v.data.to_vec(),
            whole: self.whole,
        })
    }

    /// A sheet of equal tiles cut up, `columns` across by `rows` down, into frames, layers or slices, counting along
    /// each row in turn: a flipbook becomes an animation, a strip of slices a volume. The animation has `delay` for each
    /// frame when it's into frames.
    ///
    /// # Errors
    ///
    /// [`Invalid`](crate::ErrorKind::Invalid) when the image isn't a single flat picture, doesn't divide evenly (into
    /// whole blocks, for blocks), or is PVRTC.
    pub fn cut(self, columns: u32, rows: u32, into: Axis) -> Result<Self> {
        let s = self.info.shape;
        ensure!(
            s == Shape::flat(s.width, s.height),
            Invalid,
            "only a single flat picture can be cut up"
        );
        ensure!(columns > 0 && rows > 0, Invalid, "an image can't be cut into nothing");
        let (w, h) = (s.width / columns, s.height / rows);
        ensure!(
            !matches!(self.info.format, Format::Block(b) if b.is_pvrtc()),
            Invalid,
            "PVRTC's blocks can't be cut apart"
        );
        let (uw, uh) = self.info.format.unit_size();
        ensure!(
            w > 0 && h > 0 && w * columns == s.width && h * rows == s.height && w % uw == 0 && h % uh == 0,
            Invalid,
            "{} by {} can't be cut into {columns} by {rows}",
            s.width,
            s.height
        );
        let n = columns * rows;
        let mut data = Vec::with_capacity(self.data.len());
        let row = self.info.format.row_bytes(w);
        let tall = self.info.format.rows(h) as usize;
        for band in self.data.chunks_exact(row * columns as usize * tall) {
            for x in 0..columns as usize {
                for line in band.chunks_exact(row * columns as usize) {
                    data.extend_from_slice(&line[x * row..(x + 1) * row]);
                }
            }
        }
        let mut info = self.info;
        info.shape = Shape::flat(w, h);
        match into {
            Axis::Frames(delay) => {
                info.shape.frames = n;
                info.animation = (n > 1).then(|| Animation::even(n, delay));
            }
            Axis::Layers => info.shape.layers = n,
            Axis::Slices => info.shape.depth = n,
        }
        Ok(Self {
            info,
            data,
            whole: self.whole,
        })
    }
}

fn alpha_used(channels: Channels, sample: Sample, data: &[u8]) -> Transparency {
    if !channels.has_alpha() {
        return Transparency::Opaque;
    }
    let n = channels.count();
    let mut most = Transparency::Opaque;
    if sample == Sample::U8 {
        for p in data.chunks_exact(n) {
            match p[n - 1] {
                255 => {}
                0 => most = Transparency::Cutout,
                _ => return Transparency::Blended,
            }
        }
        return most;
    }
    let mut mid = [[0.0; 4]; RUN];
    let mut numbers = [[0.0; RUN]; 4];
    for run in data.chunks(RUN * n * sample.bytes()) {
        let mid = &mut mid[..run.len() / (n * sample.bytes())];
        load(channels, sample, run, mid, &mut numbers);
        for p in mid {
            if p[3] <= 0.0 {
                most = Transparency::Cutout;
            } else if p[3] < 1.0 {
                return Transparency::Blended;
            }
        }
    }
    most
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Block;

    fn flat(format: Format, w: u32, h: u32, data: Vec<u8>) -> Image {
        Image::flat(format, w, h, data).unwrap()
    }

    #[test]
    fn numbers_survive_a_wider_format() {
        let bytes: Vec<u8> = (0..=255).collect();
        for sample in [Sample::U16, Sample::F16, Sample::F32] {
            let wide = Format::Plain(Channels::Rgba, sample);
            let there = flat(Format::GRAY8, 256, 1, bytes.clone()).convert(wide).unwrap();
            let back = there.convert(Format::GRAY8).unwrap();
            assert_eq!(back.data(), bytes, "{sample}");
        }
        let words: Vec<u8> = (0..=u16::MAX).flat_map(u16::to_ne_bytes).collect();
        let u16s = Format::Plain(Channels::Gray, Sample::U16);
        let there = flat(u16s, 65536, 1, words.clone()).convert(Format::RGB32F).unwrap();
        assert_eq!(there.convert(u16s).unwrap().data(), words);
        let signed = flat(
            Format::Plain(Channels::Gray, Sample::S8),
            4,
            1,
            vec![0x80, 0x81, 0, 0x7F],
        );
        assert_eq!(
            signed
                .clone()
                .to_rgba8()
                .data()
                .iter()
                .step_by(4)
                .copied()
                .collect::<Vec<_>>(),
            [0, 0, 128, 255]
        );
        assert_eq!(signed.convert(Format::GRAY8).unwrap().data(), [0, 0, 0, 255]);
    }

    #[test]
    fn floats_are_shown_as_light() {
        let light = [0.0f32, 0.215_860_5, 1.0, 9.0, f32::NAN, -1.0];
        let data = light.iter().flat_map(|v| v.to_ne_bytes()).collect();
        let shown = flat(Format::Plain(Channels::Gray, Sample::F32), 6, 1, data).to_rgba8();
        assert_eq!(
            shown.data().iter().step_by(4).copied().collect::<Vec<_>>(),
            [0, 128, 255, 255, 0, 0]
        );
        assert_eq!(shown.info().color.transfer, Transfer::Srgb);
    }

    #[test]
    fn alpha_there_and_back() {
        let image = flat(Format::RGBA8, 3, 1, vec![200, 100, 50, 128, 9, 9, 9, 0, 1, 2, 3, 255]);
        assert_eq!(image.transparency(), Transparency::Blended);
        let p = image.premultiply();
        assert_eq!(p.data(), [100, 50, 25, 128, 0, 0, 0, 0, 1, 2, 3, 255]);
        assert_eq!(p.clone().premultiply(), p);
        assert_eq!(p.unpremultiply().data()[..4], [199, 100, 50, 128]);
        let holes = flat(Format::GRAY_ALPHA8, 2, 1, vec![9, 0, 9, 255]);
        assert_eq!(holes.transparency(), Transparency::Cutout);
        assert_eq!(
            flat(Format::RGB8, 1, 1, vec![0; 3]).transparency(),
            Transparency::Opaque
        );
    }

    #[test]
    fn sheets_are_cut_into_tiles() {
        // Two across, two down, each 2 by 1.
        let sheet = flat(Format::GRAY8, 4, 2, vec![1, 2, 3, 4, 5, 6, 7, 8]);
        let volume = sheet.clone().cut(2, 2, Axis::Slices).unwrap();
        assert_eq!(volume.shape(), Shape::volume(2, 1, 4));
        assert_eq!(volume.data(), [1, 2, 3, 4, 5, 6, 7, 8]);
        let tall = sheet.clone().cut(2, 1, Axis::Layers).unwrap();
        assert_eq!(tall.data(), [1, 2, 5, 6, 3, 4, 7, 8]);
        assert_eq!(
            tall.picture(Part {
                layer: 1,
                ..Part::default()
            })
            .unwrap()
            .data(),
            [3, 4, 7, 8]
        );
        assert!(sheet.cut(3, 1, Axis::Layers).is_err());
        let blocks = flat(Format::Block(Block::Bc1), 8, 4, (0..16).collect());
        assert!(blocks.clone().cut(4, 1, Axis::Layers).is_err());
        assert_eq!(blocks.cut(2, 1, Axis::Layers).unwrap().shape().layers, 2);
    }
}
