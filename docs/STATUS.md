# Status (2026-09-30)

The playable build now uses independently authored world-space ship dynamics.
Steering rotates the chassis separately from momentum; team grip governs
slip. Craft can turn through a full rotation, collide with actual road/wall
quads, leave the road and travel ballistically. Jump flags no longer inject
an upward impulse. Ship contacts use world positions and relative velocity,
including contacts across section boundaries. Recovery returns to a local
floor without awarding checkpoint progress.

Retail preset 1 uses **L2/R2 airbrakes**, Cross thrust, Circle fire and
Triangle view. D-pad Down raises the nose and Up lowers it; the left analog
stick adds proportional steering/pitch with a dead zone. Cockpit is the
initial view and follows chassis orientation. The chase camera has a damped
rig; both views interpolate between the nominal 30 Hz simulation states.
These changes replace the old movement model, but the handling, camera and
AI constants still need measured retail calibration.

The build also contains eight original pilot meshes, four teams, both
classes, seven rivals, pickups/boosts, all six weapons, targeting/effects,
three-lap timing/results, native HUD art and eleven original CD-DA tracks.
The title screen reads **Rebuilt with PSoXide** under the logo. All logic is new Rust; no
original C engine or game executable is linked.

**This is still a prototype.** Championship/unlocks, runtime track switching,
records/saves, original frontend artwork/flow/options, original sound effects
and voices remain unfinished. Alternate-route checkpoint qualification,
polygon-accurate pads and projectile behavior also need work. The
[gameplay ledger](GAMEPLAY.md) records the remaining systems.

## Current validation

The uninstrumented selection screen updates its rotating pilot preview at
one fresh display per VBlank: 2,341 measured intervals after warm-up, zero
missed flips, **59.29 Hz** (the emulator's nominal 60 Hz rate). Menus render
their own scene instead of the entire track. Pause copies the frozen race
frame into the next framebuffer before drawing its overlay; its measured
281-interval window has zero missed flips, and two pause captures are
pixel-identical. Results also use a separate 2D path, but their cadence has
not yet been captured for this implementation. The frontend remains
provisional despite the native fonts and pilot preview.

The latest normal controller capture exercises thrust, steering, both
brakes, cockpit/chase, pause and resume. Racing still misses VBlanks; its
mixed screen/race capture is approximately **56.4 fps**, and must not be
called a racing-only result. Exact windows and missed-frame counts are in
[the handling evidence manifest](performance/2026-09-30-world-handling.json).
The racing window before pause measures **55.27 fps with 101 missed flips**
over 1,491 intervals. Measurements use FIFO DMA in PSoXide, not a console.
Stable nominal 60 Hz gameplay across all maps is not established.

All 14 normal gameplay/music builds fit RAM and pass load-delay hazard and
scratchpad call-tree guards. TRACK10/14 leave the smallest additional static
margin, **14,812 bytes** below the reserved 32 KiB stack. The current controller
capture reaches 23,880 bytes of stack; this is a sampled high-water mark,
not an all-map bound. New systems will require memory reclamation/streaming.
Gameplay retains its 128-entry grid cache, dynamic ship packets and the
48,000-unit draw distance. A fresh renderer-only TRACK11/276 check preserves accepted pixels
byte-for-byte over 599 completed frames, with zero missed VBlanks.

The shared core passes 24 tests, the cooker 5, and Python tooling 38; the
unchanged geometry/ordering suites add 4 checks (71 total). All **224 host
races** across 14 folders, four teams, both classes and both modes finish,
including the seven rivals after the player. This proves completion and
bounded simulation state for the tested inputs, not retail handling parity,
alternate-route coverage or an all-map gameplay cadence pass.

Normal disc builds refresh
`~/Downloads/ps1 games/WipEout PSoXide.{cue,bin,exe}` (the XA music is inside
the BIN). The current library build is TRACK02. Telemetry/renderer probes
leave this playable copy alone. Open the CUE for music.

Original DR fonts, weapon icons and speedometer art replace the old ASCII
race HUD. Its observed European v1.1 layout is adapted vertically to
320x240; exact pixel parity and persistent lap records remain unverified.
The original music previously produced a non-clipping capture with source
correlation 0.999993. Synthesized engine/event tones still stand in for the
original VAB bank. That earlier checkpoint is recorded in the
[HUD/music manifest](performance/2026-09-30-retail-ui-music.json).

## Texture audit

The complete disc inventory contains **7,629 TIM images in 186 containers**,
including unused variants. Their pixel payloads total 16,035,118 bytes;
doubling both dimensions would require four times that storage. Each cooked
map loads 367–394 images with 427,084–482,952 pixel bytes before palettes
and packing. All 14 metadata-only audit cooks preserve the existing binary
assets byte-for-byte.

The cooker now emits `textures.csv` identifying each image's page, palette,
UV rectangle and dimensions. `cargo wo audit-projection` joins this metadata
to captured GPU packets and measures affine texel magnification. A sampled
TRACK02 frame identifies 34 images and 13 magnified ones, with zero unmatched
nondegenerate textured triangles. This is one view, not full-game stretch
coverage. There are no replacement images or Original/Reworked toggle yet;
selective replacements and an exclusive streamed texture bank must fit the
existing 1 MiB VRAM budget. Both framebuffers remain necessary for drawing
an offscreen image and presenting it at VBlank, including at nominal 60 Hz.

The following combined gameplay measurements are **historical**: they
predate the current HUD/music and world-movement implementation.

## Combined gameplay baseline

The final TRACK11 capture (`captures/gameplay-11-reference-final`) contains
17,999 completed frames, including the player's three laps and the results
screen while all seven rivals finish. The player finishes third in 3:31.40;
the last rival finishes in 4:29.36. Original game tuning is not implied by
these provisional race times.

Measured player-racing frames 30..12,681 give **58.38 fps**, **197 missed
VBlank slots**, zero packet-arena overflow frames, 408,008 mean CPU work
cycles and a 705,886-cycle peak. The largest peak is around TRACK11 section
441: update costs 81,218 cycles, track rendering 232,495, and combined
scenery/ships/effects 349,584. The full race/results measurement averages
58.65 fps with the same 197 misses; do not use its stationary results frames
to characterize racing performance.

These are FIFO-DMA emulator measurements from deterministic two-render-frame
simulation scheduling. They establish a combined workload reference, not a
normal-clock cadence or console pass. No further performance tuning was
applied at that checkpoint. Original effects/SFX, the subsequently replaced movement model, championship
and streaming change this budget again.

The [source-only evidence manifest](performance/2026-09-30-gameplay.json)
records summaries, build guards and hashes. A renderer-only TRACK11/276
compatibility capture also preserves the accepted pixels byte-for-byte and
has zero missed VBlanks.

Evidence: `capture.json` records the executable, emulator, SDK, guest/shared/
cooker source and cooked data hashes; `race-summary.json` separates racing
from results. Controller captures are `gameplay-02-reference-controls` and
`gameplay-02-time-trial-final`. Simulation/build evidence is under
`local/gameplay/all-roads` and `local/gameplay/field-verification`.

## Renderer-only milestone

**All 14 maps and all 22 main/alternate fly-through routes now sustain one
new display frame every VBlank in PSoXide.** The final instrumented sweep
covers 141,904 completed frames and all 6,732 section records, with zero
measured missed VBlanks, repeated displays or packet-arena overflows.

Every normal, non-instrumented map also passes 9,000 controller polls:
126,000 polls and 125,594 measured display intervals in total, with zero
repeated framebuffers. The accepted renderer images remain frozen in the sweep capture directories.
Current default build images contain gameplay.

All completed route frames preserve the baseline camera poses and emitted
geometry counts. Three fixed choke-point views are byte-identical to their
controls and pass the cadence gate; additional stationary checks cover
TRACK11 sections 287 and 432. GTE reference audits and all 35 host tests pass.
See [ALL_MAPS.md](ALL_MAPS.md) for per-map results and evidence.

The emulator reports **59.29 Hz** for this one-VBlank / nominal 60 Hz target.
This is a renderer fly-through result, not a measured 60.000 fps or original
console claim. Gameplay performance is separate. Draw distance stays at 48,000
world units: the optimized +25% trial still falls to 39.60 fps in the hardest
fixed view. The earlier TRACK02 three-lap evidence remains below.

The toughest moving frame uses 577,954 CPU cycles against about 571,236 per
VBlank. Pipelining absorbs that short overrun, but there is effectively no
dependable worst-case CPU budget for gameplay yet. The newly added
simulation, ships,
collisions, weapons, effects and audio must fit the same frame budget; this
renderer milestone does not reserve time for them. Further optimisation and
combined gameplay/render profiling remain necessary before claiming a
complete game at nominal 60 Hz.

Source is maintained in the private [EBonura/wipeout-psx](https://github.com/EBonura/wipeout-psx)
repository. Disc-derived data, builds and captures stay local and ignored.
Nothing has run on a console yet.

The implementation and validation rationale are in
[RENDERER_OPTIMISATION.md](RENDERER_OPTIMISATION.md).

## What exists

The guest and cooker are new Rust implementations. No original C engine or
original game executable is linked. Only disc assets are reused. Gameplay
is independently authored in `shared/wo-race`, with provisional
handling and combat constants. Renderer-only builds keep their original
fly-through tick. See [PROVENANCE.md](PROVENANCE.md).

### Cooker (`host/wo-cook`, std Rust)

- `iso.rs`: reads ISO 9660 files from a `.cue` (first track), a raw
  MODE2/2352 `.bin` or a 2048-byte `.iso`.
- `lzss.rs`: the `.CMP` archive LZSS (13-bit window, 4-bit length,
  break-even 2).
- `tim.rs`: 4/8bpp CLUT TIMs, kept native for VRAM upload.
- `track.rs`: `TRACK.TRV/TRF/TRS` and `LIBRARY.TTF`, all big-endian on disc,
  into little-endian tables. Each section gets its own copy of the vertices
  its faces use, stored as i16 offsets from the section centre, so the GTE
  only sees 16-bit inputs. Face corners are reordered into texture order
  (0,0),(1,0),(0,1),(1,1), which is also GPU quad order, with the
  flip-texture flag applied.
- `objects.rs`: `.PRM` (scenery, sky). Every primitive type is handled.
  Light-sourced types use their stored colours. Each polygon has a one-word
  header (four 7-bit indices and shape flags) and compact template without
  XY words. Sprites (BSPR/TSPR) have a separate table. Objects above
  `MAX_POINTS` (110) vertices are split into parts.
- `vram.rs`: shelf packing into the 64-halfword page columns right of the
  two 320x240 framebuffers, and deduplicated CLUTs in lines 480..510.
  Line 511 is left for the HUD font.
- `chunks.rs`: culling groups of 8 consecutive sections, each with the
  scenery objects nearest it, under two bounding spheres.
- `gameplay.rs`: eight pilot meshes and per-section road frames, with
  pickup/boost face bounds; native ship texture sampling footprints.
- Per-track sky offsets (`main.rs`, `sky_y`) come from the rewrite's track
  table.

All 14 track folders cooked and passed validation in the initial session.
The current format was rebuilt here for TRACK02 (Altima VII): 834,776 bytes,
593 sections, 2,644 faces, 321 scenery/sky parts, 8,475 polygons and 123
sprites, 14 VRAM columns.

### Format (`shared/wo-format`, no_std)

One `.wot` per track, version 7: header, sections, section vertices,
faces, tiles, texture slots, objects, object vertices, polygon headers/templates, sprites,
chunks and VRAM blocks. Everything is 4-byte aligned and read in place.
`Vertex` and `Slot` are `align(4)` for aligned word reads; sizes and format
version remain unchanged.

### Guest (`game/`)

- `main.rs`: boot, VRAM upload, font, fixed 30 Hz gameplay / 60 Hz fly-through tick (psx-tick),
  pipelined frame loop, HUD. Boot texture-upload storage is reused by the
  two frame banks after the synchronous upload completes.
- `render.rs`: `Frame` (OT of 2048, a 40K-word dynamic packet budget and
  a complete retained polygon bank sized for the cooked map per framebuffer) and `TrackRenderer`.
  - A whole frame is one DMA walk. The draw environment and the clear are
    packets in the farthest OT slot, and the flip is queued behind the
    frame's GP0(1Fh). The CPU builds frame N+1 while the GPU draws N.
  - The GTE is loaded with the camera rotation halved, which doubles the
    depth range SZ covers. Depths are therefore in half world units.
  - Track faces are flat textured quads (GP0 2Ch). A face nearer than
    `Z_SPLIT4` splits 4x4 with the tile's near textures, nearer than
    `Z_SPLIT2` 2x2 with med, and further away draws whole with far. This is
    the original's texture LOD scheme. The split uses midpoint subdivision,
    which is symmetric, so a shared edge splits identically in both faces.
  - Scenery retains invariant packet words separately for each framebuffer;
    only XY and OT links change. Every object fits its retained bank, while
    the unchanged 40K-word arena holds dynamic commands. GT3/GT4 and sky
    paths are specialised. Constant-colour textured Gouraud polygons are
    cooked as equivalent flat textured packets.
  - A 512-entry cache stores static midpoint grids. Scenery projection
    preloads the next three vertices while the GTE processes the current
    triple. Track projection keeps its measured faster direct-load path.
  - Full-width bounding transforms use exact split-coordinate GTE products.
    Matrix-checked sphere bounds reduce offscreen work without changing
    emitted geometry. Empty groups of 16 OT slots are skipped during DMA;
    the 2,048 depth slots and packet order remain unchanged.
  - Track and object passes run on separate scratchpad stack layouts. The
    SDK stack guard checks their full call trees after hazard patching.
  - Track back-face tests use `scene::screen_area_mac0_scheduled`. Scenery
    fills the same two input and eight result slots with screen-bound
    arithmetic; neither hardware-required gap is shortened.
  - Projected SXY and SZ live in the 1 KiB scratchpad. Rejection order is
    back-face, then offscreen outcodes, then depth.
  - Fog fades face colour to black between `FOG_START` and `Z_FAR`.
- `geometry.rs`: pure packed screen tests and midpoint arithmetic, with
  host tests for boundary conditions and signed rounding.
- `hud.rs`: ASCII packet metadata cached from the SDK atlas. Verified blank
  glyphs advance the cursor without a draw command. Telemetry startup checks
  every ASCII glyph against the SDK. Formatting and emission share a
  scratchpad stack; each short text run is batched with the same GPU order.
- `gameplay.rs`: selection, race/pause/results, chase/cockpit camera,
  posed pilot meshes, visible combat, race HUD and temporary SPU audio.
- `shared/wo-race`: deterministic race rules, handling, rivals, pickups,
  contacts, recovery, targeting and bounded projectile/effect pools.
- `camera.rs`: fly-through along section centres, looking 6 sections ahead.
  Up/Down changes speed, Start pauses in normal builds. Telemetry builds
  advance one tick per rendered frame for repeatable poses.
  `--benchmark-section N` freezes the camera and suppresses the timing HUD.

### Build (`cargo wo build`)

Hydrates the SDK revision in `sdk.lock.json` from `../PSoXide` with
`git archive` into `.psoxide`, then cooks, then compiles with the SDK's
delay-slot filler flags. It then patches and proves hazards through
the hazard checks in `host/wo-tools`, bounded to the link map's `.text`:
texture bytes such as 0x11111111 decode as branches and made the unbounded
patcher fail. Last, it masters `build/wipeout-psx.bin/.cue`.
`make run` opens the result in the PSoXide GUI.

## Measurements (PSoXide-emulator, TRACK02, fly-through)

The table below preserves the first session's Timer 1 HBlank readings;
263 scanlines is one NTSC frame. The HUD remains available in normal builds.
Use the new telemetry baseline below for subsequent profiling.

| View | fps | CPU lines | sky | track | scenery | prims seen / drawn |
|---|---|---|---|---|---|---|
| Track only, no scenery | 60 | under 263 | | | | |
| Start stadium (section 15) | 45 | 304 | 22 | 92 | 166 | 1297 / 425, plus 150 track quads |
| Canyon (section 49) | 58 | 255 | 22 | 117 | 97 | 918 / 276, plus 197 track quads |

Stadium progression across this session's fixes: 373, 341, 318, 304.

In that first capture, GPU busy was 36-38% of wall time, from `--gpu-frame-stats-log`
`gpu_cycles` against 565k bus cycles per vblank. The GPU has well over 2x
headroom in that capture. The new bounded route measures 47.3%; these
windows differ, so this is not a before/after comparison.

## Follow-up: SDK telemetry baseline (2026-09-30)

- Added the `emulator-telemetry` feature, frame markers, stage spans,
  simulation/render counts, geometry counts, camera coordinates and arena
  overflow reporting. Normal builds emit no telemetry.
- `cargo wo build --telemetry` puts the instrumented EXE, BIN/CUE, Cargo
  cache and link map in `build/telemetry/`. Normal build outputs remain
  separate. Both variants build and prove zero load-delay hazards.
- `cargo wo profile` saves raw CSVs, software screenshots, exact image and
  frontend hashes, and a summary. Three summary tests cover warm-up and
  partial-frame exclusion, missing telemetry and overflow reporting.
- Surveyed the engine/SDK and HL performance lessons. Projection already
  uses the SDK; wholesale engine submission is not a direct fit for the
  cooked WipEout packets and tile LODs. See [PROFILING.md](PROFILING.md).

Accepted capture: `captures/2026-09-30-baseline-fifo/`. TRACK02, 600 frame
markers, first 30 complete frames excluded, partial final frame excluded:
569 measured frames, guest ids 30..598, through the early stadium/canyon.
SDK pin remains `3918b8c8440b136c369d7cc07ff8bf4fe4f51867`.
Frontend checkout was `e27c23784aca35d376ac822fa86c0ee7a3e4fdd2`; its exact
binary SHA-256 is recorded in `capture.json` (checkout HEAD alone does not
prove binary provenance).

| Measurement | FIFO baseline |
|---|---:|
| Mean guest frame rate | 49.58 fps |
| Mean frame cycles | 683,058 |
| CPU work: update + render + submit | 642,680 |
| Presentation wait | 39,969 |
| Sky | 46,990 |
| Track | 234,296 |
| Scenery | 312,428 |
| GPU busy fraction | 47.3% |
| Mean track quads / scene primitives | 184.4 / 592.0 |
| Frames exhausting packet arena | 0 |

Scenery is 49.4% of `render` time; track is 37.1%. Stages are nested:
`render` includes sky, track, scenery, camera, clear setup and HUD, so do
not sum both levels. This establishes a baseline, not a speedup.
The software stadium and canyon screenshots were inspected, and the
shared `psoxide-dev vblank-chart` generated `chart.html` from complete
measured rows. Its "vblank" row label means guest frames for this log.
The interactive profiler UI and real hardware remain untested.

FIFO DMA is now the emulator default; explicitly setting the environment
variable to `1` matches an unset run. Use `--dma-model legacy` to select
`PSOXIDE_EXPERIMENTAL_DMA_FIFO=0` for a separate control. Older advice that
unset selects legacy is stale. The FIFO baseline gates future comparisons.
The final legacy control in `captures/2026-09-30-baseline-legacy/` averages
52.11 fps and 50.3% GPU busy, with no arena overflows. It uses the same
telemetry executable, but different pacing advances the camera differently;
do not treat its primitive counts as a same-pose rendering comparison.

## Earlier NCLIP optimisation pass (2026-09-30)

The local `e3010c5` commit had already added scratchpad stacks, format v7
and deterministic telemetry poses. The earlier 49.58 fps capture uses the
old VBlank-driven camera and is historical, not this pass's A/B control.

| Measurement | `s4-control` | `s4-final-route` |
|---|---:|---:|
| Mean guest frame rate | 59.08 fps | 59.21 fps |
| CPU work cycles | 515,771 | 503,105 |
| Scenery cycles | 275,964 | 267,062 |
| Track cycles | 153,836 | 151,508 |
| Sky cycles | 37,486 | 36,009 |
| GPU busy fraction | 58.65% | 58.75% |
| Arena overflow frames | 0 | 0 |

Both captures use FIFO DMA, 600 frame markers, and 569 post-warm-up
complete frames. `cargo wo compare-profiles` verifies matching camera
positions, section, primitive/section/object counts, back-face/screen
rejections and overflow flags for all 599 completed frames. The frontend
profile CSV does not expose the emitted depth-rejection counter.

Fixed-pose checks, with timing HUD omitted:

- Section 15: identical display bytes; CPU work 483,980 -> 471,455 (-2.59%).
- Section 49: identical display bytes; CPU work 396,809 -> 386,127 (-2.69%).
- A no-op timing probe made section 15's CPU work 2.37% slower while
  preserving every display byte. This validates the fixed-pose checkpoint.

The accepted renderer change is just the SDK scheduled NCLIP call. It adds
no packet pool or persistent RAM. A 512 KiB retained-packet experiment was
rejected: fixed output matched but full-route CPU work improved only 0.76%
and frame rate was essentially unchanged. Its source patch is kept locally
in `local/s4-experiments/retained-packets.patch`; it is not enabled or shipped.

Both normal and telemetry builds pass hazard scans and scratchpad stack
checks. Eight Python profiling/comparison tests and the SDK's scheduled
NCLIP host-equivalence test pass. A normal-build
60M-instruction smoke capture renders correctly with `guest_profile=empty`.
The measured route and the two fixed poses are not a full lap or proof on
real hardware. Near-plane clipping remains unresolved.

## Full-lap cadence milestone (2026-09-30)

The short 600-marker route hid heavy views late in the lap. A 7,900-marker
control at `78e6147` plus cadence instrumentation found **385 missed slots**
and 858,767 worst CPU work cycles. The final first lap is compared against
that exact route; the longer endurance capture verifies repeated laps.

| Comparable first lap | Control | Final |
|---|---:|---:|
| Measured complete frames | 7,869 | 7,869 |
| Mean frame rate | 56.526 | 59.290 |
| Mean CPU work cycles | 495,465 | 337,878 |
| Worst CPU work cycles | 858,767 | 588,050 |
| Missed VBlank slots | 385 | 0 |
| Packet-arena overflow frames | 0 | 0 |

A source-only [measurement manifest](performance/2026-09-30-cadence.json)
records the summaries, comparisons and binary hashes. Raw evidence is in
`captures/s5-endurance/`: 23,499 completed guest
frames, 23,469 after warm-up, 23,468 complete display intervals, mean CPU
work 337,722 cycles, worst 588,445, GPU busy 51.38%. The independent
`route.csv` reports a display-start change at every measured VBlank.
The pipelined renderer can absorb an occasional CPU build longer than one
interval; the cadence gate checks actual display flips, not average CPU
budget or rounded FPS.

All 7,899 complete first-lap rows match the control's poses, section/object
counts, submitted quads/primitives, back-face/screen rejections and overflow
flags. Fixed views at sections 15, 49 and 538 match control display bytes;
CPU work falls 33.91%, 30.87% and 30.11%, respectively. The section-538
control uses the scheduled-NCLIP renderer; the 15/49 controls precede it.
`captures/s5-normal-final/` verifies the non-telemetry image for 8,000 pad
polls with zero repeated displays and `guest_profile=empty`.

The accepted changes are packed clipping/depth tests, scheduled NCLIP
work overlap, specialised GT3/GT4 loops, retained packets with separate
buffer ownership, a bounded subdivision cache, aligned corner/UV reads,
local arena/stat counters and cached HUD metadata. Authored texture LODs,
draw distance, polygon budgets and near-plane behaviour are preserved.
The earlier partial retained-bank trial remains historical; the accepted
bank covers every TRACK02 polygon and avoids per-polygon fallback branches.

Memory is tight: retained banks use 713,600 bytes plus 4,096 bytes of
indices, and the grid cache uses 26,112 bytes. The normal image ends at
`0x801f6624` (6,364 bytes below the reserved 32 KiB stack); telemetry ends
at `0x801f7624` (2,268 bytes below it). No allocator is used. Larger tracks
or new features need a fresh link/memory check; disc streaming can reclaim
resident texture-upload data. Console performance and other tracks are
not covered by this milestone.

Validation: 15 Python measurement/cadence/comparison tests, two host
geometry tests, guest HUD packet checks, normal and telemetry builds with
zero load-delay hazards and passing full scratchpad call-tree checks.
Shared-format and cooker host test builds pass (neither has unit tests).
Comment-only cleanup was rebuilt and its `.text` bytes were verified
identical to the endurance and normal-run images. Old experiment images
are compressed in their capture directories after checksum verification.

```sh
cargo wo profile --out captures/three-laps --frames 23500 --steps 12000000000
cargo wo check-cadence captures/three-laps --frames 23500
```

## Findings

- RAM load stalls dominate: 153M stall cycles against 212M retired
  instructions (`--ram-load-stall-line-log`). I-cache refills were
  negligible (4.6M). About a sixth of the stalls is the idle spin on
  `gp1_queue_pending`, which is harmless.
- `Vertex` with 2-byte alignment compiled to `lwl`/`lwr` pairs, two
  uncached loads per word. Fixed with `align(4)`.
- Near-face subdivision costs about half the track time. With splitting
  off, the stadium track pass drops from 96 to 43 lines, but near faces
  then look bad.
- The template copy is about 15% of scenery time (176 to 150 lines when
  skipped).
- Culling every section and object each frame cost about 20 lines. The
  chunks fixed most of that.
- Winding: track faces are front-facing with a positive screen area once
  corrected for flipped faces. Single-sided scenery is front-facing
  positive too.
- The world is y-down and the look-at is a proper rotation, so the image
  is not mirrored.

## Next steps

1. Calibrate world movement and both cameras against repeatable retail
   observations: acceleration/coasting, short and sustained steering,
   single/both airbrakes, bank/pitch, jumps and recovery. Fix alternate-route
   lap/checkpoint qualification and refine AI/combat/contacts.
2. Finish original frontend flow/art/options, HUD details, weapon/effect
   meshes and original VH/VB sound/voices alongside the existing CD-DA.
3. Stream cooked assets for runtime track selection, championship/unlocks,
   records/saves and the sound bank within RAM.
4. Measure the combined workload across all maps/classes and crowded combat,
   jump/recovery scenarios. Keep draw distance unchanged until gameplay
   passes the cadence gate.
5. Extend projection measurements across those views; choose selective 2x
   replacements and implement an Original/Reworked texture-bank switch.
6. Fix near-plane clipping with the pinned attributed clipping kernel,
   retaining authored LODs and fixed-view geometry regressions.
7. Verify timing, GTE schedules, audio and images on original hardware.

## Known issues

- Adjacent faces at different split levels leave T-junction cracks. Not
  visible yet in captures.
- Cells crossing the near plane are dropped, not clipped, so small holes
  can appear right at the camera.
- Scenery polygons with any vertex nearer than `Z_NEAR` are dropped whole.
- Translucency is set only on textured primitives, with the page's default
  blend mode.
- Animated scenery (start booms, red lights, pumps) is static.
- The normal fly-through follows the main route. Telemetry builds can take
  all authored alternate branches with `benchmark-alt-route`; the all-map
  survey checks the main/alternate union against every section.

## Commands

```sh
cargo wo build --disc "/path/to/WipEout (Europe) (v1.1).cue"   # first time
cargo wo build                                                 # after that
cargo wo profile --out captures/new-baseline                   # telemetry + capture
make run                                                       # PSoXide GUI
```

Original raw headless capture (current repeatable captures use `cargo wo profile`):

```sh
../PSoXide-emulator/target/release/frontend launch --path build/wipeout-psx.cue \
  --steps 250000000 --route-screenshot-dir shots --route-screenshot-interval 120
```

Add `--gpu-frame-stats-log`, `--ram-load-stall-line-log` or
`--pc-line-log` (with `--*-start-route-tick 120`) for the profiles above.
Ticks 240 and 720 of that run are the stadium and canyon views in the table.
