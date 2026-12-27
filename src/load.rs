//! Reading images: [`read`], [`probe`], and [`Loader`] for anything out of the ordinary.

use std::sync::Arc;

use crate::bytes::size;
use crate::error::{Result, bail, ensure};
use crate::{Error, ErrorKind, Frames, Image, Info, Kind, Shape, read as readers};

/// Reads images, with settings. [`read`] and [`open`](crate::open) are this with none changed.
#[derive(Debug, Clone)]
pub struct Loader {
    kind: Option<Kind>,
    keep: Keep,
    max_bytes: u64,
    upright: bool,
    page: Option<u32>,
}

/// Which parts of an image to read: all of an axis, or only its first. What isn't kept is skipped where the format
/// allows, not read and thrown away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "one for each axis")]
pub struct Keep {
    /// Every frame of an animation, or the first.
    pub frames: bool,
    /// Every mipmap level, or the largest.
    pub levels: bool,
    /// Every layer of an array, or the first.
    pub layers: bool,
    /// Every face of a cube map, or the first (+X).
    pub faces: bool,
}

impl Keep {
    /// Everything.
    pub const ALL: Self = Self {
        frames: true,
        levels: true,
        layers: true,
        faces: true,
    };
    /// The first picture at its largest size, which is what an image viewer shows. A volume keeps its slices.
    pub const FIRST: Self = Self {
        frames: false,
        levels: false,
        layers: false,
        faces: false,
    };

    fn trim(self, mut s: Shape) -> Shape {
        for (keep, n) in [
            (self.frames, &mut s.frames),
            (self.levels, &mut s.levels),
            (self.layers, &mut s.layers),
            (self.faces, &mut s.faces),
        ] {
            if !keep {
                *n = (*n).min(1);
            }
        }
        s
    }
}

type Read<'a> = Box<dyn FnOnce(&Shape) -> Result<Pixels> + 'a>;

/// What a reader makes of a file before it touches a pixel: what the image is, and how to read the part of it that's
/// wanted.
pub(crate) struct Plan<'a> {
    pub info: Info,
    /// Given the shape wanted (the info's, or less of it along some axes), the pixels.
    pub pixels: Read<'a>,
}

/// Pixels read, and whether they were all there.
pub(crate) struct Pixels {
    pub data: Vec<u8>,
    pub whole: bool,
}

impl<'a> Plan<'a> {
    pub fn new(info: Info, pixels: impl FnOnce(&Shape) -> Result<Pixels> + 'a) -> Self {
        Self {
            info,
            pixels: Box::new(pixels),
        }
    }
}

/// What readers need to know of the loader's settings.
#[derive(Clone, Copy)]
pub(crate) struct Options {
    pub page: Option<u32>,
    pub max_bytes: u64,
}

impl Options {
    /// The page to read out of `pages`, `usual` when none was asked for.
    #[allow(dead_code, reason = "only some readers have pages")]
    pub fn page(&self, pages: u32, usual: u32) -> Result<u32> {
        let page = self.page.unwrap_or(usual);
        ensure!(page < pages, Invalid, "page {page} of a file with {pages}");
        Ok(page)
    }
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

impl Loader {
    /// Reads everything, upright, up to 2 GiB of pixels.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            kind: None,
            keep: Keep::ALL,
            max_bytes: 1 << 31,
            upright: true,
            page: None,
        }
    }

    /// Reads files as this kind, whatever they look like.
    #[must_use]
    pub const fn kind(mut self, kind: Kind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// Reads only some of an image: [`Keep::FIRST`] for a thumbnail.
    #[must_use]
    pub const fn keep(mut self, keep: Keep) -> Self {
        self.keep = keep;
        self
    }

    /// Refuses images whose pixels, of what's kept, take more bytes than this.
    #[must_use]
    pub const fn max_bytes(mut self, bytes: u64) -> Self {
        self.max_bytes = bytes;
        self
    }

    /// Whether pictures stored on their side are turned upright (they are by default). [`Info::orientation`] says how
    /// they're stored either way.
    #[must_use]
    pub const fn upright(mut self, upright: bool) -> Self {
        self.upright = upright;
        self
    }

    /// Reads this page of a TIFF or size of an icon, from 0. By default that's a TIFF's first and an icon's largest.
    #[must_use]
    pub const fn page(mut self, page: u32) -> Self {
        self.page = Some(page);
        self
    }

    /// Reads an image from a file's bytes. Its name is only for the kinds that don't say what they are, TGA and
    /// `.cube`; for any other it can be anything.
    ///
    /// # Errors
    ///
    /// Whatever [`ErrorKind`] lists but [`Io`](ErrorKind::Io).
    pub fn read(&self, bytes: &[u8], name: &str) -> Result<Image> {
        let kind = self.kind_of(bytes, name)?;
        self.image(bytes, kind).map_err(|e| e.reading(kind))
    }

    /// What [`read`](Self::read) would make of a file, without reading its pixels. The two always agree.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read)'s, but for what's only found among the pixels.
    pub fn probe(&self, bytes: &[u8], name: &str) -> Result<Info> {
        let kind = self.kind_of(bytes, name)?;
        let plan = self.plan(bytes, kind).map_err(|e| e.reading(kind))?;
        Ok(self.shown(plan.info))
    }

    /// The frames of an image one at a time, so that a long animation takes the memory of one picture rather than of
    /// every frame. Each is what [`read`](Self::read) has for it: see [`Frames`].
    ///
    /// Where frames are stored as changes to the one before (GIF, PNG and WebP), [`max_bytes`](Self::max_bytes) is the
    /// limit for one of them, so animations can be opened that [`read`](Self::read) and [`probe`](Self::probe) refuse.
    /// Any other image is read whole here.
    ///
    /// # Errors
    ///
    /// As [`read`](Self::read)'s, but for what's only found among the pixels of those three.
    pub fn frames(&self, bytes: impl Into<Arc<[u8]>>, name: &str) -> Result<Frames> {
        let bytes = bytes.into();
        let kind = self.kind_of(&bytes, name)?;
        self.frames_of(&bytes, kind).map_err(|e| e.reading(kind))
    }

    fn frames_of(&self, bytes: &Arc<[u8]>, kind: Kind) -> Result<Frames> {
        let info = self.trimmed(readers::plan(kind, bytes, self.options())?.info, kind)?;
        if info.shape.frames > 1 {
            let mut one = info.clone();
            one.cut_from = info.cut_from.or(Some(info.shape));
            one.shape.frames = 1;
            one.animation = None;
            self.allow(&one)?;
            if let Some(reel) = readers::reel(kind, bytes, self.options()) {
                return Ok(Frames::drawn(reel?, self.shown(info), one.clone(), self.shown(one)));
            }
        }
        self.image(bytes, kind).map(Frames::whole)
    }

    /// [`read`](Self::read) for a file on disk.
    ///
    /// # Errors
    ///
    /// Whatever [`ErrorKind`] lists.
    #[cfg(feature = "fs")]
    pub fn open(&self, path: impl AsRef<std::path::Path>) -> Result<Image> {
        with_file(path.as_ref(), |bytes, name| self.read(bytes, name))
    }

    /// [`probe`](Self::probe) for a file on disk. All of the file is read, though none of its pixels are made.
    ///
    /// # Errors
    ///
    /// As [`open`](Self::open)'s.
    #[cfg(feature = "fs")]
    pub fn probe_file(&self, path: impl AsRef<std::path::Path>) -> Result<Info> {
        with_file(path.as_ref(), |bytes, name| self.probe(bytes, name))
    }

    fn kind_of(&self, bytes: &[u8], name: &str) -> Result<Kind> {
        ensure!(!bytes.is_empty(), Empty, "the file is empty");
        if let Some(kind) = self.kind.or_else(|| Kind::of(bytes, name)) {
            return Ok(kind);
        }
        if let Some(what) = crate::kind::unread(bytes) {
            bail!(Unsupported, "{what} files aren't read yet");
        }
        bail!(UnknownFormat, "not an image of a kind that's read")
    }

    fn options(&self) -> Options {
        Options {
            page: self.page,
            max_bytes: self.max_bytes,
        }
    }

    fn plan<'a>(&self, bytes: &'a [u8], kind: Kind) -> Result<Plan<'a>> {
        let mut plan = readers::plan(kind, bytes, self.options())?;
        plan.info = self.trimmed(plan.info, kind)?;
        self.allow(&plan.info)?;
        Ok(plan)
    }

    /// What a reader says of a file, checked, with only what's kept.
    fn trimmed(&self, mut info: Info, kind: Kind) -> Result<Info> {
        info.kind = Some(kind);
        let s = info.shape;
        let sizes = [s.width, s.height, s.depth, s.levels, s.frames, s.layers, s.faces];
        ensure!(sizes.iter().all(|&n| n > 0), Empty, "an image with no pixels");
        ensure!(
            s.levels <= s.full_levels(),
            Corrupt,
            "{} mipmap levels of a {} by {} image",
            s.levels,
            s.width,
            s.height
        );
        info.shape = self.keep.trim(s);
        info.cut_from = (info.shape != s).then_some(s);
        if info.shape.frames < 2 {
            info.animation = None;
        }
        Ok(info)
    }

    /// Refuses what takes more than the limit.
    fn allow(&self, info: &Info) -> Result<()> {
        let s = info.shape;
        let need = info.bytes();
        ensure!(
            need <= self.max_bytes && isize::try_from(need).is_ok(),
            LimitExceeded,
            "{} by {} takes {need} bytes, over the limit of {}",
            s.width,
            s.height,
            self.max_bytes
        );
        Ok(())
    }

    /// `info` as the image has it once turned upright, if it will be.
    fn shown(&self, mut info: Info) -> Info {
        let turned = info.orientation > 1;
        info.upright = !turned || self.upright && !info.format.is_block();
        if turned && info.upright && info.orientation > 4 {
            for s in std::iter::once(&mut info.shape).chain(&mut info.cut_from) {
                std::mem::swap(&mut s.width, &mut s.height);
            }
        }
        info
    }

    fn image(&self, bytes: &[u8], kind: Kind) -> Result<Image> {
        let plan = self.plan(bytes, kind)?;
        let need = size(plan.info.bytes());
        let Pixels { data, whole } = (plan.pixels)(&plan.info.shape)?;
        // A reader's own mistake, but one that must not reach a caller as an index out of bounds.
        ensure!(
            data.len() == need,
            Corrupt,
            "{} bytes of pixels where {need} were due",
            data.len()
        );
        let mut image = Image {
            info: plan.info,
            data,
            whole,
        };
        let shown = self.shown(image.info.clone());
        if shown.orientation > 1 && shown.upright {
            image.data = crate::orient::turn(&image, shown.orientation);
        }
        image.info = shown;
        Ok(image)
    }
}

#[cfg(feature = "fs")]
fn with_file<T>(path: &std::path::Path, then: impl FnOnce(&[u8], &str) -> Result<T>) -> Result<T> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    std::fs::read(path)
        .map_err(|e| Error::caused(ErrorKind::Io, "reading the file failed", e))
        .and_then(|bytes| then(&bytes, &name))
        .map_err(|e| e.at(path))
}

/// Reads an image from a file's bytes: all of it, whatever it has. The name is only for the kinds that don't say what
/// they are, TGA and `.cube`.
///
/// ```
/// let gif = include_bytes!("../tests/files/two.gif");
/// let image = pixelsmelt::read(gif, "two.gif")?;
/// assert_eq!(image.shape().frames, 2);
/// # Ok::<(), pixelsmelt::Error>(())
/// ```
///
/// # Errors
///
/// As [`Loader::read`]'s.
pub fn read(bytes: &[u8], name: &str) -> Result<Image> {
    Loader::new().read(bytes, name)
}

/// Reads an image's frames one at a time, holding one picture rather than all of them.
///
/// ```
/// let gif = include_bytes!("../tests/files/two.gif");
/// let mut frames = pixelsmelt::frames(&gif[..], "two.gif")?;
/// assert_eq!(frames.info().animation.as_ref().unwrap().delays.len(), 2);
/// while let Some(image) = frames.next_frame() {
///     assert_eq!(image?.data().len(), 4 * 4 * 4);
/// }
/// # Ok::<(), pixelsmelt::Error>(())
/// ```
///
/// # Errors
///
/// As [`Loader::frames`]'s.
pub fn frames(bytes: impl Into<Arc<[u8]>>, name: &str) -> Result<Frames> {
    Loader::new().frames(bytes, name)
}

/// What an image is, without reading its pixels.
///
/// # Errors
///
/// As [`Loader::probe`]'s.
pub fn probe(bytes: &[u8], name: &str) -> Result<Info> {
    Loader::new().probe(bytes, name)
}

/// Reads an image from a file on disk: all of it, whatever it has.
///
/// # Errors
///
/// As [`Loader::open`]'s.
#[cfg(feature = "fs")]
pub fn open(path: impl AsRef<std::path::Path>) -> Result<Image> {
    Loader::new().open(path)
}

/// An error for a kind whose feature is off.
#[allow(dead_code, reason = "not with every feature on")]
pub(crate) fn disabled(kind: Kind) -> Error {
    Error::new(
        ErrorKind::FeatureDisabled,
        format!("this build of pixelsmelt is without its `{}` feature", kind.feature()),
    )
}
