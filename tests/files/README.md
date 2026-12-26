# Test files

- `two.gif`: 4 by 4, two frames, some of it clear. Made by hand for the examples in the documentation.
- `bc6h_texconv.txt`: what Microsoft's texconv makes of 448 random BC6H blocks, unsigned and signed, one hash each. It
  comes from mipple's tests.
- `mipple/*.ktx2`: random blocks in each of mipple's 28 formats, 32 by 32 with mipmaps, written by mipple 0.9.102 with
  `ktx2::write(&texture, Some(19), None, PrepMode::On)`, so every level is split. Each is named after its Vulkan format.
  The blocks are the low bytes of an xorshift generator that starts at `0x9E3779B97F4A7C15 ^ format`, with which the test
  makes them again.
