# Remastered textures

The TEXTURES option (REMASTERED or ORIGINAL) switches between two sets of
textures that the build cooks from your own disc. Nothing derived from the
original art is stored in this repository: the remastered set is computed by
the cooker (`host/wo-cook`) every time it reads the disc.

## What the cooker computes

`surface.rs` identifies 11 source images by dimensions and a fingerprint of
palette and pixel words. On the US disc they occur at 30 scene indices across
both classes. The cooker rebuilds all 30 at higher resolution, using local
colour interpolation and subtle material shading on the new grid. The Altima
tower and Karbonis plant facade use interpolation alone to keep the original
architectural details. All surfaces keep the original 4bpp CLUT, transparency
and blend class. Unknown images keep the disc art.

The cooker remaps object UVs independently on each axis. The extra texels cost
texture memory without adding polygons or guest shading work. It tracks the
occupied width of each VRAM row, including transparent pixels, and can split a
column into two upload rectangles to avoid storing unused margins, which keeps
the intro and music at their original sector addresses on the US disc.

Both Altima Rapier 64x64 surfaces double on each axis. Arridos uses 216x144 in
both classes. Silverstream's ice face grows to 160x128 in both classes. Venom
keeps 128 columns beside the three adjacent surfaces and stores the leftmost 56
columns separately; the 24 columns of overlap keep each polygon on one page.
Its granite grows to 80x80. Firestar uses two 128x160 lava panels and 80x80
vents in both classes. In Rapier, the first road page also holds the most
frequent distant tiles that fit alongside the first three materials.

Skies: opaque 128x218 skies are widened to 256x218 with edge-directed sampling
(`sky.rs`). The pinned SDK cooker quantises the result into eight 4bpp palettes
using the actual mesh rings; overlapping UV rows share palette entries. The sky
keeps its 64x218 VRAM words and its 256-word palette allocation. The cooker
doubles U and sets each polygon's CLUT in its existing packet, so no extra
geometry or frame-time conversion is needed.

Sizes depend on the track and class because small changes to texture placement
can affect frame pacing. To compare builds, run
`tools/journey-drive/lap-matrix.sh` with separate output directories and compare
each route's `lap-cadence.csv` as well as `summary.csv`.

## Options

- `cargo wo build --no-texture-pack` cooks the disc's textures alone; the
  TEXTURES option then has nothing to switch to.
- `wo-cook --no-dense-scenery` keeps the disc's scenery sizes but still widens
  the skies.
- `wo-cook --pack DIR` adds local replacement images: PS1 TIMs named after the
  archive entry they replace (`TRACKnn/SCENE/NNN.tim`, `TRACKnn/LIBRARY/NNN.tim`,
  `TRACKnn/SKY/NNN.tim`, `COMMON/ALLSH/NNN.tim`, `COMMON/PILOT/NNN.tim`,
  `menu/circuit_N.tim`). Each must keep the disc texture's size and depth; a
  scenery texture or a pilot emblem may instead be exactly twice as wide and
  tall, and the cooker doubles the UVs that use it. Without `--pack`, a
  `texture-pack/` directory at the repository root is used if it exists. Git
  ignores it: images made from the original art are never committed.
