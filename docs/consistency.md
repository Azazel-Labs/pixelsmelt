# What every reader guarantees

Image formats disagree on which row comes first, which way a photo is up, what a frame of an animation is and what a
layer is. Readers here settle that, so code that works on an image from one kind of file works on one from any.

## Pixels

- **Rows run from the top**, tight, with no padding, whichever way the file has them.
- **Channels are in the order red, green, blue, alpha.** BGRA and ARGB files are put in it. A channel that a format
  leaves unused (the X of BGRX) isn't there.
- **Samples wider than a byte are in the machine's own order.**
- **A format that has only alpha** is gray and alpha, with the gray white.
- **Palettes are looked up.** `Info::stored` still says that there was one.
- **Blocks are never changed.** They come out as the file has them until `decompress` or `to_rgba8`.

## Shape

- `frames` are moments of an animation, `layers` are separate pictures of one size, `depth` is slices of a volume that a
  GPU blends between, `faces` are a cube map's six in the order +X, -X, +Y, -Y, +Z, -Z, and `levels` are mipmaps, the
  largest first.
- **One order in memory:** frames, then layers, faces, levels, slices and rows, whatever order the file has.
- **Pictures of different sizes** (a TIFF's pages, an icon's sizes) aren't an axis. `Info::pages` counts them and
  `Loader::page` picks one. Without that it's a TIFF's first and an icon's largest.

## Animation

- **Every frame is the whole picture.** What's kept, cleared or put back between frames has been done, and so has
  blending.
- **Delays are how long to show a frame.** One of 10 ms or less is made 100 ms, as browsers do, because the files that
  say so are nearly all mistakes.
- **`plays` is how many times to play it,** counting the first. `None` is for ever.
- **Timing that a file doesn't give is a guess**, 100 ms, and `Animation::declared` is false.
- **Frames read one at a time are the same,** byte for byte, in whatever order they're asked for and however damaged the
  file is. Only `is_whole` is each frame's own there.

## Orientation

- **Pictures are upright.** What EXIF or the format itself says about turning a picture is done as it's read, and
  `Info::orientation` says what it was. `Loader::upright(false)` leaves them as they're stored.
- **Blocks can't be turned.** They're left, `Info::upright` is false, and `decompress` turns them.

## Alpha and color

- **`Info::alpha` says what alpha means:** nothing, straight or premultiplied. Nothing is multiplied or divided unless
  asked for.
- **Alpha that's zero everywhere is taken as unused** in the formats whose writers often leave it unset (BMP and TGA).
- **`Info::color` says how values become light.** `declared` is whether the file said so. If it didn't, pictures are
  sRGB, and floats, signed values and one- and two-channel blocks are linear.
- **ICC profiles are kept**, not applied.

## Files that are damaged

- **What's there is kept.** A file that's cut short or goes wrong partway gives the pixels it has, with the rest zero
  and `Image::is_whole` false. Its shape is still what the header said. If there's nothing to keep, it's an error.
  A program that must refuse such files checks `is_whole`.
- **Readers are as lenient as browsers**, and more so than some other crates. A GIF with an extension of an unknown kind,
  or a frame that sticks out of the picture, has lost nothing and is whole. Damage that still makes as many pixels as
  there should be can't be told, unless the format has checksums. A KTX2's Zstandard data can have some, which aren't
  checked.
- **Nothing is allocated because a header asks for it.** A file has to be long enough to fill most of what it claims.
  `Loader::max_bytes` (2 GiB unless changed) limits the rest, which matters for animations: a small file can have
  many whole frames. `Loader::frames` holds one at a time, and there it limits that one.
- **Nothing panics.** Tests cut and change files of every kind they have, thousands of times each.

## Errors

The same failure is the same `ErrorKind` from every reader:

| Kind | When |
| --- | --- |
| `Empty` | There are no bytes, or no pixels. |
| `UnknownFormat` | It isn't an image of a kind that's read. |
| `Truncated` | It's cut short, with too little to keep. |
| `Corrupt` | It contradicts itself. |
| `Unsupported` | It's a kind or a feature that isn't read, which the message names. |
| `LimitExceeded` | It would take more than `Loader::max_bytes`. |
| `FeatureDisabled` | It would be read if a cargo feature were on. |
| `Invalid` | The call was wrong, not the file. |
| `Io` | The file couldn't be opened or read. |

## Probing

`probe` gives exactly the `Info` that `read` does with the same settings, and never touches the pixels.
