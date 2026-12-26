//! Making whole pictures of an animation's frames, which files store as changes to the frame before.

/// A part of the canvas: left, top, width, height. Always inside it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rect(pub usize, pub usize, pub usize, pub usize);

/// What's done with a frame once it's been shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    Keep,
    /// Its part of the canvas is made clear.
    Clear,
    /// The canvas goes back to what it was before it.
    Restore,
}

/// Every frame of an animation, being drawn one after another. What a frame is drawn over is always some frame
/// already drawn, perhaps with a part cleared, so nothing is kept but the frames themselves.
pub(super) struct Canvas<'a> {
    frames: &'a mut [u8],
    /// Bytes across a row.
    row: usize,
    /// Bytes of a pixel.
    pixel: usize,
    /// Bytes of a frame.
    size: usize,
    next: usize,
    /// The frame the next is drawn over, and what of it is cleared first.
    under: Option<usize>,
    clear: Option<Rect>,
}

impl<'a> Canvas<'a> {
    /// Over `frames`, which are zero.
    pub fn new(frames: &'a mut [u8], width: usize, height: usize, pixel: usize) -> Self {
        Self {
            frames,
            row: width * pixel,
            pixel,
            size: width * pixel * height,
            next: 0,
            under: None,
            clear: None,
        }
    }

    /// Goes on to the next frame, giving its pixels as they are before it's drawn, or `None` past the last.
    ///
    /// `rect` is the part that will be drawn, and `after` what happens to it later.
    pub fn frame(&mut self, rect: Rect, after: After) -> Option<&mut [u8]> {
        let at = self.next * self.size;
        if at >= self.frames.len() {
            return None;
        }
        let (before, rest) = self.frames.split_at_mut(at);
        let frame = &mut rest[..self.size];
        if let Some(i) = self.under {
            frame.copy_from_slice(&before[i * self.size..(i + 1) * self.size]);
        }
        if let Some(Rect(x, y, w, h)) = self.clear {
            for row in frame.chunks_exact_mut(self.row).skip(y).take(h) {
                row[x * self.pixel..(x + w) * self.pixel].fill(0);
            }
        }
        if after != After::Restore {
            self.under = Some(self.next);
            self.clear = (after == After::Clear).then_some(rect);
        }
        self.next += 1;
        Some(frame)
    }

    /// Fills the frames not drawn, as when a file ends early, with the last that was.
    pub fn hold(&mut self) {
        if self.next > 0 {
            let last = (self.next - 1) * self.size;
            for at in (self.next * self.size..self.frames.len()).step_by(self.size) {
                self.frames.copy_within(last..last + self.size, at);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_drawn_over_what_they_should_be() {
        // One row of three one-byte pixels.
        let mut frames = [0; 15];
        let mut c = Canvas::new(&mut frames, 3, 1, 1);
        c.frame(Rect(0, 0, 3, 1), After::Keep).unwrap().fill(1);
        // Over the first, then taken away again.
        c.frame(Rect(1, 0, 1, 1), After::Restore).unwrap()[1] = 2;
        // Over the first, then cleared.
        c.frame(Rect(2, 0, 1, 1), After::Clear).unwrap()[2] = 3;
        c.frame(Rect(0, 0, 1, 1), After::Keep).unwrap()[0] = 4;
        c.hold();
        assert_eq!(frames, [1, 1, 1, 1, 2, 1, 1, 1, 3, 4, 1, 0, 4, 1, 0]);
    }
}
