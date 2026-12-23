# Goldens

Exact frames the gates compare against, one set per region of the disc the
build was cooked from. They are screenshots of the running game, so they show
the original game's art and are not committed: make them on your own build with
`psoxide-gate bless` (below) before the first `cargo wo test`. They are cook and
build specific (a title subtitle phase or a lap record text moves them).

- `us/`: the shipping NTSC build, cooked from WipEout (USA), SCUS-94301. Taken
  from the build installed as the playable disc and checked by eye against the
  retail US disc where the same moment can be reached.
- `eu/`: the European v1.1 cook, kept for the PAL comparison profile. Taken
  before the build was pinned to the US disc, from a European cook with the
  shipping (NTSC) constants, so a `--comparison-pal` build is not guaranteed
  to match it.

A build with local replacement images (`texture-pack/`, docs/TEXTURES.md) draws
different frames; bless its own set.

`cargo wo test` picks the set from the disc the build remembers
(`.wopsx/disc.txt`), or from `--goldens us|eu`. To run one gate by hand:

    psoxide-gate run tests/journey.toml --disc build/wipeout-psx.cue \
        --golden-dir tests/golden/us/wipeout

Re-bless a frame by copying the gate's `<name>.new.png` over the golden after
looking at the old, new and diff images.

The frames depend on the emulator's timeline as well as the build. The emulator's CD
model moved the title screen 23 ticks later (CD Pause timing measured on a console), so
the title and the Start press are timed separately. The race goldens were re-blessed on
that timeline (the held item icon and a few distant ship pixels differ from the earlier
frames, the rest is the same). A strict rectangle must hold 2D content only: the menu
title strips stop above the spinning 3D model, and the pilot page leaves out the columns
the emblem crosses.

## Gate-build goldens

`us/wipeout-gatelock` and `us/wipeout-graphics-gatelock` hold the four race frames (Firestar race start and
cruise, graphics race start and mid-race). They are taken on the gate build, game feature `gatelock`
(`cargo wo build --features gatelock --disc ...`, written to `build/gatelock`), whose race loops present one
simulation step per frame on a fixed VBlank grid at interpolation phase zero, with a fixed random seed. The
frame at a given `RACE_STEPS` is then the same whatever the layout or speed of the build; on the shipping
cadence which frame is on screen at a given tick depends on how fast the build renders, so those four frames
were never reproducible across builds. `cargo wo test` runs these two routes on `build/gatelock` and the
rest on the shipping disc. Re-bless with `psoxide-gate bless tests/gatelock-journey.toml` (and
`gatelock-graphics.toml`) on the gate disc.
