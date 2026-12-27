//! [`Frames`]: an animation read a frame at a time.

use std::fmt;

use crate::bytes::size;
use crate::error::Result;
use crate::read::Reel;
use crate::{Image, Info};

/// An animation's frames, one at a time, from [`frames`](crate::frames) or [`Loader::frames`](crate::Loader::frames).
///
/// It holds the file and one picture, which it lends: [`next_frame`](Self::next_frame) draws the next frame over it.
/// Clone the [`Image`] to keep it. Each frame is the whole picture, the same as [`read`](crate::read) has it. An image
/// that isn't an animation has one frame.
///
/// For a GIF that's all it holds, but for the part of the picture that a frame says to put back after it. A WebP's
/// decoder has a picture of its own as well, a PNG's the pixels of one frame, and pictures that have to be turned
/// upright are held as they're stored too. The other kinds with frames (DDS, KTX2 and VTF textures) are read whole.
pub struct Frames {
    /// Of all of it.
    info: Info,
    /// The frame lent, and its number once there is one.
    image: Image,
    shown: Option<u32>,
    next: u32,
    source: Source,
}

enum Source {
    /// Frames that are drawn when they're asked for.
    Reel {
        reel: Box<dyn Reel>,
        /// The canvas, for a picture that's turned before it's lent. Otherwise that's the picture lent.
        stored: Option<Box<Image>>,
        /// How many frames have been drawn: the next that would be.
        drawn: u32,
    },
    /// Every frame's pixels, one after another.
    All(Vec<u8>),
}

impl Frames {
    /// Frames drawn by `reel`: `info` is of all of them, `one` of each as it's stored, and `shown` as it's shown.
    pub(crate) fn drawn(reel: Box<dyn Reel>, info: Info, one: Info, shown: Info) -> Self {
        let blank = |info: Info| Image {
            data: vec![0; size(info.bytes())],
            info,
            whole: true,
        };
        let turned = shown.orientation > 1 && shown.upright;
        Self {
            info,
            image: blank(shown),
            shown: None,
            next: 0,
            source: Source::Reel {
                reel,
                stored: turned.then(|| Box::new(blank(one))),
                drawn: 0,
            },
        }
    }

    /// The frames of an image that has been read.
    pub(crate) fn whole(mut image: Image) -> Self {
        let info = image.info.clone();
        let mut all = Vec::new();
        if info.shape.frames > 1 {
            all = std::mem::take(&mut image.data);
            image.info.cut_from = info.cut_from.or(Some(info.shape));
            image.info.shape.frames = 1;
            image.info.animation = None;
            image.data = vec![0; all.len() / info.shape.frames as usize];
        }
        Self {
            shown: all.is_empty().then_some(0),
            info,
            image,
            next: 0,
            source: Source::All(all),
        }
    }

    /// Everything about the animation but its pixels: its size, how many frames it has and when each is shown.
    #[must_use]
    pub fn info(&self) -> &Info {
        &self.info
    }

    /// The next frame, or `None` after the last. Its own [`Info`] is that of a single picture.
    ///
    /// A file that's cut short or goes wrong partway has as many frames as ever, and its last good one stays for the
    /// rest. [`Image::is_whole`] is false for those, and for one that's partly there. It's an error when there's no
    /// good one, and then there are no more frames.
    pub fn next_frame(&mut self) -> Option<Result<&Image>> {
        let n = self.next;
        if n >= self.info.shape.frames {
            return None;
        }
        self.next = n + 1;
        if self.shown != Some(n) {
            self.shown = None;
            if let Err(e) = self.show(n) {
                self.next = self.info.shape.frames;
                return Some(Err(match self.info.kind {
                    Some(kind) => e.reading(kind),
                    None => e,
                }));
            }
            self.shown = Some(n);
        }
        Some(Ok(&self.image))
    }

    /// Makes frame `n`, counting from 0, the one that [`next_frame`](Self::next_frame) gives next. Past the last,
    /// there's none.
    ///
    /// Nothing is drawn until then. Going ahead draws the frames between without lending them, and going back starts
    /// again from the first; but a GIF's are drawn only from the last one that covers all before it.
    pub fn seek(&mut self, n: u32) {
        self.next = n;
    }

    /// The number of the frame that [`next_frame`](Self::next_frame) gives next.
    #[must_use]
    pub fn position(&self) -> u32 {
        self.next
    }

    fn show(&mut self, n: u32) -> Result<()> {
        let (reel, stored, drawn) = match &mut self.source {
            Source::Reel { reel, stored, drawn } => (reel, stored, drawn),
            Source::All(all) => {
                let one = self.image.data.len();
                let at = n as usize * one;
                self.image.data.copy_from_slice(&all[at..at + one]);
                return Ok(());
            }
        };
        let canvas = stored.as_deref_mut().unwrap_or(&mut self.image);
        let mut from = 0;
        if *drawn != n {
            from = reel.fresh(n);
            if *drawn > n || *drawn < from {
                canvas.data.fill(0);
                // Nothing is drawn if this fails, and it's tried again.
                *drawn = u32::MAX;
                reel.jump(from)?;
                *drawn = from;
            } else {
                from = 0;
            }
        }
        while *drawn <= n {
            let whole = match reel.draw(&mut canvas.data) {
                Ok(whole) => whole,
                Err(e) => {
                    *drawn = u32::MAX;
                    return Err(e);
                }
            };
            if !whole && from > 0 && *drawn == from {
                // It was to cover what's before it and is cut short, so that shows after all.
                from = 0;
                canvas.data.fill(0);
                reel.jump(0)?;
                *drawn = 0;
                continue;
            }
            canvas.whole = whole;
            *drawn += 1;
        }
        if let Some(stored) = stored {
            self.image.turn_from(stored, self.info.orientation);
            self.image.whole = stored.whole;
        }
        Ok(())
    }
}

impl fmt::Debug for Frames {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frames")
            .field("info", &self.info)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}
