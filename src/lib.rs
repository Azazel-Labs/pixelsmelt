//! Images of every kind, read the same way.
//!
//! A PNG, an animated GIF, a cube map in BC7 blocks and a volume of ASTC all come out as one thing, an [`Image`]: a run
//! of pixels, and an [`Info`] that says what they are.
//!
//! ```
//! let image = pixelsmelt::read(include_bytes!("../tests/files/two.gif"), "two.gif")?;
//! let info = image.info();
//!
//! assert_eq!(info.shape.frames, 2);
//! assert!(info.has_alpha());
//! for view in image.views() {
//!     // view.part says which frame, layer, face and mipmap level this is; view.data is its pixels.
//!     assert_eq!(view.data.len(), 4 * 4 * 4);
//! }
//! # Ok::<(), pixelsmelt::Error>(())
//! ```
//!
//! Compressed blocks stay as they are, ready for a GPU, until [`Image::decompress`] or [`Image::to_rgba8`] is asked
//! for. [`Loader`] reads only part of an image, or limits how large one may be, and [`frames`] reads an animation a
//! frame at a time.
//!
//! # What's always so
//!
//! * Pixels are in rows from the top, tight, with no padding.
//! * A picture that a camera stored on its side has been turned upright.
//! * Every frame of an animation is the whole picture, not what changed since the one before.
//! * A shape has the same meaning in every format: see [`Shape`].
//! * Numbers wider than a byte are in the machine's own byte order.
//! * A damaged or malicious file gives an [`Error`], never a panic, and nothing is allocated for pixels that a file is
//!   too short to have. Animations are the exception to mind: each frame is a whole picture, however little of it
//!   changed, so a small file can make a large one. [`Loader::max_bytes`] is the limit on that, and [`frames`]
//!   holds one of them at a time.
//!
//! # Features
//!
//! Each kind of file is a feature, named in lowercase, and all are on by default. `minimal` has all that need no other
//! crate. `fs` has `open`.

// What readers share is there whichever of them are.
#![cfg_attr(not(feature = "default"), allow(dead_code))]

mod block;
mod bytes;
mod convert;
mod error;
mod format;
mod frames;
mod half;
mod image;
mod kind;
mod load;
mod orient;
mod read;
mod shape;
pub mod split;
mod write;

/// The README's code, which has to compile.
#[cfg(all(doctest, feature = "default"))]
#[doc = include_str!("../README.md")]
struct Readme;

pub use convert::Transparency;
pub use error::{Error, ErrorKind, Result};
pub use format::{Block, Channels, Format, Sample};
pub use frames::Frames;
pub use image::{Alpha, Animation, Color, Image, Info, Primaries, Transfer, View};
pub use kind::Kind;
#[cfg(feature = "fs")]
pub use load::open;
pub use load::{Keep, Loader, frames, probe, read};
pub use orient::inverse_orientation;
pub use shape::{Axis, Part, Shape};
#[cfg(feature = "ktx2")]
pub use write::ktx2::{Compress, Ktx2Options, Split};
