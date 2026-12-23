# Profiling the fly-through

The profiler provides repeatable renderer measurements and fixed-pose image checks.
The guest uses the pinned SDK's `psx-telemetry::emit` API, with
`emulator-telemetry = ["psx-telemetry/emit"]`. Normal builds compile the
emitters away. The HBlank HUD remains useful without emulator telemetry.

## Capture

From the repository root, with the disc path already remembered:

```sh
cargo wo profile --out captures/my-baseline
cargo wo profile --out captures/my-legacy-control --dma-model legacy --no-build
```

The first command builds TRACK02 with telemetry, proves load-delay hazards,
masters `build/telemetry/wipeout-psx.{exe,bin,cue}`, then runs 600 guest
frame markers with a 500M-instruction cap. Normal `build/wipeout-psx.*`
images and their Cargo cache/link map remain separate. `--track NN`,
`--frontend PATH`, `--frames N`, `--steps N` and `--warmup N` are available.
`--no-build` reuses the existing telemetry image, ignoring `--track`.
An existing output directory is rejected to preserve previous evidence.

Outputs:

- `image/wipeout-psx.{exe,bin,cue,map}`: frozen input image, copied before
  launching so later builds cannot overwrite an active capture.
- `profile.csv`: per guest frame stages and renderer counters.
- `counters.csv`: emulator snapshots of camera position and current section.
- `route.csv`, `gpu.csv`, `cpu.csv`: emulator-owned timing, GP0 census and
  CPU cycle attribution, independent of the guest's stage accounting.
- `shots/tick-*.ppm`, `final.ppm`: software display captures.
- `capture.json`: command, explicit DMA model, SDK pin, binary/disc/frontend
  SHA-256s and checkout source hashes. With `--no-build`, source hashes
  describe the current checkout; they do not certify that it built the image.
- `summary.json`, `measured-profile.csv`: complete frames after warm-up.
- `build.log` and `emulator.log`: build proof and guest profiler report.

A missing telemetry stream or a step cap reached before the requested
markers is an error. Raise `--steps` for longer routes. The counter log is
sampled by the emulator and can lag the profile's frame id; use the camera
and `current_room` columns in `profile.csv` for exact same-row attribution.

FIFO pacing is now the emulator default. The helper explicitly sets
`PSOXIDE_EXPERIMENTAL_DMA_FIFO=1`; `--dma-model legacy` explicitly sets it
to `0`. The debug skill's older advice that unset selects legacy is stale.

## Read the stages and counters

| Shared profiler name | WipEout meaning |
|---|---|
| `update` | Controller poll and fixed 60 Hz fly-through simulation |
| `render` | Entire frame build, including HUD; parent of the stages below |
| `frame_clear` | OT clear and clear/environment packet construction |
| `camera` | Camera view and GTE rotation setup |
| `sky` | Sky projection, rejection and packet construction |
| `room` | Track sections, projection, subdivision and quads |
| `model_instances` | Scenery bounds, projection, rejection and packets |
| `present` | Waiting for the preceding draw/queued VBlank flip |
| `ot_submit` | DMA submission and queueing this frame's flip |
| `room_cells_drawn` | Track sections submitted to projection |
| `room_surface_packets` | Track quads successfully emitted |
| `model_instance_draws` | Scenery object parts surviving bounds culling |
| `textured_model_faces_counter` | Scenery + sky primitives considered, including untextured ones |
| `world_commands` | Track quads + scenery/sky primitives; excludes HUD |
| `room_submit_primitive_overflows` | Boolean: packet arena exhausted |
| `current_room` | Fly-through section index |
| `camera_*_biased` | World camera coordinates + 1,000,000, matching editor-playtest |
| `sim_ticks`, `visual_frames` | Fixed ticks run and frames submitted in this guest frame |

No new global SDK ids are allocated. These adaptations keep the existing
frontend and frame profiler usable; interpret their engine-oriented labels
using the table. The guest now emits `visual_deadline_misses` from actual
VBlank-count differences between submissions. Historical captures before
the full-lap pass did not emit it; zeros in those old files prove nothing.
`visual_interval_vblanks` is one (the target), and
`visual_max_lateness_vblanks` records the same per-frame missed count.

`render` includes its children: never add it to `sky + room + models`.
CPU work in the summary is `update + render + ot_submit`, excluding the
presentation wait and a small amount of loop/counter bookkeeping.
Frame rate is 33,868,800 divided by mean guest-frame cycles. GPU busy time
uses only whole route intervals contained within the measured guest span.

The frontend writes one final, possibly partial row when stopping. The
summary always excludes it, then removes the first 30 complete frames.
Thus a 600-marker capture normally measures 569 frames. This is an early
TRACK02 route through the stadium and canyon, not a full lap.

## Chart and frame profiler

The maintained runbook is `PSoXide-editor/docs/playtest-profiling.md`; the
chart is in Rust:

```sh
cargo run --release --manifest-path ../PSoXide-editor/tools/psoxide-dev/Cargo.toml -- \
  vblank-chart --in captures/my-baseline/measured-profile.csv \
  --out captures/my-baseline/chart.html --title "WipEout TRACK02"
```

The chart calls rows "vblanks", but this frontend's `--profile-log` writes
**guest frames** between `frame_begin` markers. A slow guest frame spans
more than one VBlank. Treat the horizontal axis as guest frames; use
`route.csv` for actual route-tick cadence. The chart's fixed 564,480-cycle
budget line is its nominal 60 Hz reference, not a measured display period.

For live inspection, open the telemetry CUE in the PSoXide frontend and
inspect its frame profiler. The same SDK stage ids drive its render
breakdown. The headless `--dump-guest-profile` report is in `emulator.log`.
This session validated the headless report and generated chart; it did not
exercise the interactive profiler UI.

## SDK and engine survey (2026-09-30)

Read the engine's `render3d`, `world_render`, `projection.rs`, `scratch.rs`,
`classic_affine.rs`, `attributed_clip.rs`; the SDK's `ordered.rs`,
`material.rs`, `psx-fx`; and the HL throughput/pipeline notes plus the
editor's PS1 performance research document.

- `projection.rs` re-exports `psx_gte::scene` scheduled helpers. This port
  already uses the SDK's `rtpt_kick().read()` for triples, including their
  register schedules. The later scenery NCLIP helper fills the SDK's
  required wait slots with scalar bounds arithmetic.
  The loop currently reads immediately; scheduling useful scalar work
  between kick and read remains a measured optimisation candidate.
- `attributed_clip.rs` re-exports `psx_math::attributed_clip`. Use that
  allocation-free kernel for the near-plane fix. It needs signed view-space
  distances and interpolated UV/colour attributes; clamped GTE SZ alone
  cannot recover a vertex behind the camera. WipEout tile LOD and GPU quad
  corner order must survive the adapter.
- `render3d` and `world_render` expect engine model/grid-world records,
  materials, depth policies and command arenas. They are not direct readers
  of this port's PRM packets or three-resolution tiled track faces. Importing
  the whole engine solely to wrap these formats adds another translation
  layer; reuse the SDK kernels first.
- `classic_affine` provides retained-world projection/subdivision and packet
  writers, largely around GT3/GT4 and continuous UV attributes. The port's
  FT4 near/medium/far cells use separate authored textures. Adopting its
  subdivision policy requires a visual-equivalence experiment, not a
  mechanical call substitution.
- `scratch::FixedScratch` avoids clearing unused arrays. The port's 25-point
  grid is fully written before projection, so eliminating initialization
  is worth checking in generated code. At survey time the 1,008-byte SXY/SZ reservation left no stack room.
  `e3010c5` subsequently split objects at 110 points and added distinct
  stack/point/grid layouts for the track and object passes.
- `psx_gpu::ordered::OrderedCommandStream` requires painter order before
  append and may flush when full. The port already uses the SDK's
  `OrderingTable` with asynchronous DMA and stable double-buffer ownership.
  Ordered streaming is not a substitute for its depth sort. `material.rs`
  is useful when fixing blend modes; the cooker already packs invariant
  CLUT, tpage, UV and colour words.
- `psx-fx` supplies particles, RNG and shake. Useful for later gameplay,
  not the present scenery bottleneck.
- The HL notes record repeated failed retained-packet experiments before
  changing cooked ownership and submission together. For this port, measure
  a separately budgeted, double-buffered scenery packet pool while keeping
  the exact culling/order and dynamic arena capacity. Do not consume the
  existing arena with retained packets and silently drop dynamic geometry.

The initial survey above is historical: scratchpad stacks and compact
headers landed in `e3010c5`, and the following pass adopted scheduled NCLIP.
The early 512 KiB retained-packet trial saved only 0.76% route CPU work and
was rejected. The later full-lap pass uses a larger retained bank with
specialised loops, a subdivision cache and packed clipping tests; see
STATUS.md for accepted measurements and the substantial RAM tradeoff.
Near-plane clipping remains the next correctness task.

## Deterministic and fixed-pose comparisons

Since `e3010c5`, telemetry builds advance the fly-through once per rendered
frame; normal builds still use the VBlank-driven 60 Hz clock and controls.
The old 49.58 fps baseline therefore follows different camera samples.
Compare new experiments to `captures/s4-control/`, or rebuild both sides
with the current profiling mode. Telemetry route frames can be aligned by
`guest_frame`; route-tick screenshots still need camera/pose verification.

Freeze a camera at a section boundary and omit timing-dependent HUD text:

```sh
cargo wo profile --out captures/fixed-control --benchmark-section 15 --frames 180
cargo wo profile --out captures/fixed-probe --benchmark-section 15 --frames 180 \
  --features benchmark-timing-probe
cargo wo compare-profiles captures/fixed-control captures/fixed-probe --fixed
```

The probe executes 1,024 volatile increments per frame without altering
render inputs. It increased CPU work by 2.37% with identical display bytes
at section 15. After changing the renderer, capture that fixed pose again
without the probe and compare with `--fixed`. Section 49 provides a second
view with different geometry. The fixed-pose option requires telemetry and
is cleared on ordinary builds; `--no-build` cannot apply build options.

For moving deterministic routes:

```sh
cargo wo compare-profiles captures/s4-control captures/s4-final-route
```

The comparer rejects missing/truncated frames, different poses or geometry
counts, changed back-face/screen rejection counts and any arena overflow.
It excludes the open final row, then reports CPU work/fps after warm-up.
`--fixed` additionally requires stationary poses and byte-identical final
PPM captures. Matching moving-route counters is not a full pixel proof;
the fixed captures supply the visual check. The frontend omits the depth
rejection counter from its profile CSV, so it is not a compared field.

Current accepted NCLIP change: 515,771 -> 503,105 mean CPU work cycles
(-2.46%), 59.08 -> 59.21 fps. All 599 completed route frames match the
compared fields, and both fixed views match every pixel. Captures and the
rejected experiment patch remain local/ignored.

## Full-route cadence gate

A lap takes about 7,807 fixed simulation ticks. Use at least 7,900 markers
for a lap, or 23,500 for three:

```sh
cargo wo profile --out captures/endurance --frames 23500 --steps 12000000000
cargo wo check-cadence captures/endurance --frames 23500
```

The gate rejects incomplete runs, arena overflows, missed guest VBlank
slots, missing route intervals, and any measured VBlank whose
`display_start_changed` is not one. It excludes warm-up and the open final
guest frame. Checking actual display flips prevents a rounded average FPS
or a brief stationary benchmark from passing while hiding stalls.

The accepted PSoXide timing model gives about 571,236 CPU cycles per
VBlank, or 59.29 Hz with the profiler clock. The target here is one new
frame per VBlank. Do not alter the clock denominator or label this an
exact 60.000 fps measurement. Real-console timing remains a separate test.

The shipped image is also captured without telemetry:

```sh
PSOXIDE_EXPERIMENTAL_DMA_FIFO=1 ../PSoXide-emulator/target/release/frontend launch \
  --path build/wipeout-psx.cue --steps 4000000000 --stop-at-poll 8000 \
  --route-log captures/normal-route.csv --dump-guest-profile
```

After the first 30 controller polls, every completed route row must change
the display start. The log must confirm 8,000 polls and an empty guest
profile. This checks normal controls/clock behaviour as well as the
separate deterministic telemetry build.

## All tracks and alternate branches

See [ALL_MAPS.md](ALL_MAPS.md) for the 22-route survey, choke points and
+25% draw-distance experiment. `cargo wo survey-tracks --out captures/new-survey
--jobs 3` cooks the inventory, plans complete laps, checks measured section
coverage and records repeated display intervals. Builds are serialized;
concurrent emulator runs use private frozen images. `--tracks 1,2` selects
folders and `--features benchmark-far-125` enables the experimental cutoff.

Raw files are compressed only after every archive member passes a SHA-256
comparison. Some older local captures also have individual `.csv.gz` and
`.ppm.gz` files to recover disk space. Decompress those before using tools
that expect plain CSVs. No source or disc data was removed.

## Renderer optimisation checks

`benchmark-bound-checks` compares every split-coordinate GTE bound transform
against the original CPU Q12 dot product. `benchmark-projection-checks`
compares every pipelined scenery XY/depth result against the direct RTPT
path. Both require telemetry and deliberately add work, so their frame
rates are correctness evidence only:

```sh
cargo wo profile --out captures/render-audit --track 11 \
  --frames 6652 --steps 6000000000 \
  --features benchmark-bound-checks,benchmark-projection-checks
```

The normal-image checker records actual display flips and rejects a short
capture, discontinuous route log, instrumented image or repeated framebuffer:

```sh
cargo wo profile-normal --out captures/normal-track11 --track 11 --polls 9000
```

It excludes the first 30 controller polls, freezes the image and link map,
and records image, frontend and source hashes. `--no-build --image-source`
checks an already frozen normal image. A failed cadence check still writes
`summary.json` and exits with status 1. Normal images use VBlank-driven camera
stepping, so compare their cadence rather than matching telemetry frame poses.

Host checks for this pass:

```sh
cargo test --manifest-path host/wo-tools/Cargo.toml --workspace
cargo test --manifest-path host/wo-cook/Cargo.toml
CARGO_TARGET_DIR=build/order-tests cargo test --manifest-path tools/order-tests/Cargo.toml
rustc --test game/src/geometry.rs -o build/geometry-tests
build/geometry-tests
```

The OT tests follow the actual pinned SDK's tag words through sparse, dense,
randomised and boundary-slot lists, checking exact primitive order before
and after empty-group skipping. Build-time load-delay proofs and complete
scratchpad call-tree checks remain mandatory for every image.
