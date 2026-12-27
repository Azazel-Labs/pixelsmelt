# A tour

## Reading

`pixelsmelt::open(path)` reads a file and `pixelsmelt::read(bytes, name)` reads bytes. What kind it is comes from the
bytes. The name only matters for TGA and `.cube`, which don't say. `probe` gives the `Info` alone.

`Loader` has the settings:

- `keep(Keep::FIRST)`: only the first frame, layer and face at the largest level, or any choice of those.
  `info.cut_from` then says what all of the file has.
- `max_bytes(n)`: refuse images whose pixels take more.
- `page(n)`: which page of a TIFF, or size of an icon.
- `kind(k)`: read as this kind, whatever it looks like.
- `upright(false)`: leave photos the way they're stored.

## What you get

An `Image` is an `Info` and one run of bytes.

`info.shape` says how much there is and `info.format` how it's held: `Format::Plain(channels, sample)` or
`Format::Block(block)`. `image.view(part)` finds the bytes of one level of one picture and `image.views()` goes through
them all. A view knows its size, its row and slice lengths, and its rows. That's what a texture upload needs.

`info.has_alpha()` is whether alpha means anything, and `image.transparency()` whether any pixel uses it, and if so
whether a cutout is enough or it has to be blended.

`info.animation` has the delays, and `frame_at(time)` says which frame to show.

## A frame at a time

`read` has every frame of an animation as a whole picture, which for a long one is a lot of memory. `frames(bytes, name)`
draws them one after another on the same picture instead, and lends it:

```rust no_run
fn play(bytes: Vec<u8>) -> pixelsmelt::Result<()> {
    let mut frames = pixelsmelt::frames(bytes, "a.gif")?;
    let delays = frames.info().animation.as_ref().map_or(vec![], |a| a.delays.clone());
    while let Some(image) = frames.next_frame() {
        show(image?.data());
    }
    // To play it again, or to go anywhere else in it.
    frames.seek(0);
    Ok(())
}

fn show(pixels: &[u8]) {}
```

It holds the file, that picture, and little more for a GIF. PNG and WebP hold about one more picture. The next frame
is quick to get. Going back starts from the first again and draws all up to the one wanted, except in a GIF, where it
starts from the last frame that covers everything.

`max_bytes` is for one picture here, so animations can be played that `read` and `probe` refuse. The first frame can be
an error, where `read` gives one, and a file damaged later repeats its last good frame. A still image is one frame.
Textures with frames (DDS, KTX2 and VTF) are read whole.

## Changing it

| Call | Gives |
| --- | --- |
| `decompress()` | Plain pixels that hold all that the blocks do (BC6H gives half floats) |
| `to_rgba8()` | 8-bit RGBA to look at, from anything |
| `convert(format)` | Another plain format |
| `premultiply()`, `unpremultiply()` | Alpha multiplied into the colors, or taken out |
| `picture(part)` | One piece, as an image |
| `cut(columns, rows, into)` | A sheet of tiles made into frames, layers or slices |
| `turned(orientation)` | Turned or flipped |

Nothing here compresses into blocks. [mipple](https://github.com/Azazel-Labs/mipple) does that.

## Smaller textures: the field split

Blocks don't compress well as they are, because every 8 or 16 bytes mix endpoints, indices and modes. Putting each kind
of field together, losslessly, lets Zstandard find more. mipple does this when asked (its `prep`), and marks the file
with the key `mipple.prep`.

A GPU can't read blocks in that form, so something has to put them back when the texture is loaded. pixelsmelt does:
`open` on such a KTX2 gives ordinary blocks, with nothing to ask for. `Info::stored` ends in "fields split" for those
files. For a container of your own, `split::split` and `split::join` are the two halves. `join` writes into memory you
give it and allocates nothing.

`to_ktx2_with` writes such files too. `Split::Auto` splits only the levels that come out smaller. Other KTX2 readers
can't read them, so it's off unless asked for.

By mipple's own measurements it saves about 4 to 8% of a texture compressed with Zstandard at level 19, when mipple
encoded it for quality alone. The harder mipple is told to favor small files, the less there is left to gain, and with
its strongest settings most formats come out larger.
