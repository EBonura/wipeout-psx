# All-track renderer survey (2026-09-30)

**All 14 folders and all 22 main/alternate routes now pass the strict
one-new-display-per-VBlank gate in PSoXide.** The final sweep covers 141,904
completed guest frames, 141,244 after warm-up, and all 6,732 section records.
There are zero missed guest VBlank slots, repeated measured display intervals
or packet-arena overflows.

The normal, non-instrumented images also pass independently: 9,000 controller
polls for every folder, 126,000 polls total and 125,594 measured display
intervals, with zero repeated framebuffers and an empty guest profile.

The emulator reports **59.29 Hz** for this nominal 60 Hz cadence. These are
renderer fly-through tests. Gameplay and original-console timing remain
unverified. Each instrumented route covers a lap plus a start overlap; the
normal captures exceed the longest planned main route.

The default build now includes the [gameplay reference](GAMEPLAY.md). The
figures below describe the frozen renderer-only milestone; use
`--features ""` when building its fly-through.

## Before and after

Misses count repeated displays, independently checked against guest deadline
counters. Section IDs are zero-based cooked indices. A dash means the map has
no alternate branch. All current worst one-second display windows sustain
59.29 fps. CPU peaks can cross one VBlank's cycle count briefly while the
pipelined renderer still meets every display deadline.

| Folder | Sections covered | Baseline main / alternate misses | Current main / alternate misses | Current worst CPU cycles |
|---|---:|---:|---:|---:|
| TRACK01 | 319 | 0 / - | 0 / - | 392,386 |
| TRACK02 | 593 | 0 / - | 0 / - | 509,950 |
| TRACK03 | 593 | 1 / - | 0 / - | 510,115 |
| TRACK04 | 362 | 0 / - | 0 / - | 400,093 |
| TRACK05 | 362 | 0 / - | 0 / - | 393,125 |
| TRACK06 | 319 | 0 / - | 0 / - | 391,818 |
| TRACK07 | 557 | 16 / 16 | 0 / 0 | 531,067 |
| TRACK08 | 528 | 117 / 116 | 0 / 0 | 571,381 |
| TRACK09 | 540 | 2 / 1 | 0 / 0 | 506,307 |
| TRACK10 | 467 | 92 / 73 | 0 / 0 | 549,054 |
| TRACK11 | 528 | 137 / 131 | 0 / 0 | 577,954 |
| TRACK12 | 557 | 16 / 15 | 0 / 0 | 530,596 |
| TRACK13 | 540 | 3 / 1 | 0 / 0 | 500,128 |
| TRACK14 | 467 | 92 / 73 | 0 / 0 | 549,054 |

The former choke points are cleared: TRACK07/12 around section 234,
TRACK08/11 around 275-287 and 432, and TRACK10/14 around 86 and 388-390.
[RENDERER_OPTIMISATION.md](RENDERER_OPTIMISATION.md) explains the retained
packet banks, GTE scheduling, culling, GPU packet simplification and HUD work.

## Output and correctness checks

Every completed frame in the 22-route sweep matches the baseline camera
position, section, track-quad count and total emitted world-command count.
Culling counters can change because the tighter bounds avoid work earlier.
The final back-face counter optimisation was separately checked against the
preceding candidate, preserving every exposed culling counter on a full lap.

| Fixed view | Baseline CPU cycles | Current CPU cycles | Current misses | Pixels |
|---|---:|---:|---:|---|
| TRACK07 / 234 | 601,808 | 505,775 | 0 | Byte-identical |
| TRACK10 / 389 | 573,942 | 484,646 | 0 | Byte-identical |
| TRACK11 / 276 | 667,141 | 565,292 | 0 | Byte-identical |

TRACK11/287 also passes a 600-marker stationary check and TRACK11/432 a
150-marker check. A 6,651-completed-frame audit compares every pipelined
scenery projection and full-width GTE bounding transform against their
reference calculations, with no assertion failures or overflows. Audit
frame rates are not performance results because the checks add work.

## Draw distance

The default remains **48,000 world units**. The optimized renderer was
retested with `benchmark-far-125`, extending the cutoff and fog endpoint to
60,000 while preserving the fog start and texture LOD thresholds.

At the identical TRACK11/276 camera, CPU work rises from 565,292 to 678,556
cycles, and the measured rate falls from 59.29 to **39.60 fps**, with 59 missed
VBlank slots over 119 measured frames. A global +25% increase therefore still
fails the target. The earlier pre-optimisation trials remain in the baseline
manifest; a smaller increase has not been qualified across all maps.

## Coverage and memory

The main camera follows `.next`. The telemetry-only `benchmark-alt-route`
feature takes each alternate branch at its authored entry. The host planner
reproduces integer stepping, and measured section IDs must cover both route
plans. Their union covers every section in every folder. This does not test
every future ship position, speed or camera angle.

Boot texture-upload RAM is reused for the two frame banks. Every scenery
object has complete retained packets, and the 40K-word dynamic arena remains
available for dynamic commands. All 36 final normal/telemetry images pass the
linker, load-delay hazard proof and full scratchpad call-tree checks. The
smallest additional static headroom below the 32 KiB stack reserve is 79,836
bytes for normal builds and 75,740 bytes for telemetry builds.

The accepted TRACK02 normal and telemetry renderer images remain frozen in
the sweep capture directories. Current default images include gameplay.
Assets, builds and raw captures
remain local and ignored.

## Evidence and reproduction

- [Final results, comparisons and hashes](performance/2026-09-30-60hz.json).
- [Earlier baseline and distance trials](performance/2026-09-30-all-maps.json).
- Local final evidence: `captures/s14-all-maps/` and
  `captures/s14-normal-all/`. Each complete route has a verified archive and
  SHA-256 member manifest. Fixed-view and audit captures are identified in
  the final JSON report.
- 28 Python tests, three cooker tests, two OT tests and two geometry tests
  pass. The guest also checks cached HUD packets against the SDK atlas.

```sh
cargo wo survey-tracks --out captures/new-all-maps --jobs 3
cargo wo profile-normal --out captures/normal-track11 --track 11 --polls 9000
cargo wo profile --out captures/fixed-track11 --track 11 \
  --benchmark-section 276 --frames 150 --steps 120000000
```

The survey cooks from the remembered private disc. Compilation is serialized;
emulators use frozen images. Use a fresh output directory after source
changes. See [PROFILING.md](PROFILING.md) for audits and additional commands.
