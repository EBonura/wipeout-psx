# Renderer optimisation pass (2026-09-30)

The acceptance gate is one fresh display per VBlank over each complete main
and alternate fly-through, with no packet overflow. The normal image has a
separate controller-poll/display check. [ALL_MAPS.md](ALL_MAPS.md) records the
results; [PROFILING.md](PROFILING.md) gives reproduction commands.

## Storage and submission

The cooked VRAM payload is needed only during boot. The build keeps a resident
geometry-only prefix and places the complete upload input in a union with the
two frame banks. The synchronous upload finishes and its borrow ends before
those banks are initialized in place. This frees enough RAM for complete
retained scenery packets on every map, including the largest ones. Only
commands actually written into the 40K-word dynamic arena consume its budget.

Every object has a retained packet range in each bank. Scenery changes only
projected XY words and ordering-table links; invariant colours and UVs stay
in place. The static subdivision-grid cache grows from 128 to 512 entries.
Its word-address hash avoids division while preserving the collision groups
of the five-word face stride in a power-of-two cache.

The ordering table still has 2,048 depth slots. An activity byte tracks each
group of 16. Before submission, the highest slot of each wholly empty group
jumps to the preceding occupied group. Occupied slots and primitive order
are untouched. Host tests traverse the actual pinned SDK's DMA tag layout
before and after this step, including dense lists, group edges and HUD slots.

## GTE work

Scenery projection preloads the next three vertices into CPU registers while
RTPT processes the current three. It checks the end pointer before reading,
then handles the remaining one or two vertices through the direct path.
Track projection retains direct LWC2/SWC2 transfers: the pipelined variant
made its compiled loop slower. GTE input gaps remain in place; independent
instructions fill CPU MFC2 result-delay slots before depth stores.

Bounding transforms use the full camera matrix in the otherwise unused light
matrix registers. For each relative coordinate, split `d = low + 65536*high`,
where `low` is signed 16-bit. The two products give exactly:

```text
floor(R*d / 4096) = floor(R*low / 4096) + 16*(R*high)
```

The high product is skipped when all high halves are zero. Calculating those
halves fills the first product's two input and eight result wait slots. The
second product retains both gaps. The existing distance gate bounds products
well inside signed 32-bit MAC results. Audit builds compare every resulting
coordinate with the original CPU dot product and every pipelined projection
with the direct RTPT result.

Mesh sphere tests check the actual integer camera plane norms before using
23/16 of the radius horizontally and 81/64 vertically, rounded outwards.
The checks are `|right +/- forward| <= 5888` and
`|4*down +/- 3*forward| <= 20736` in Q12. A 64-world-unit guard covers the
halved projection matrix and integer rounding. Sprites, sky, chunk tests and
matrices failing the checks retain the previous wider bounds. The near
subdivision hull test retains a 16-pixel guard and requires all four original
corners to be in front of the near plane. Full-route comparisons check poses
and emitted geometry against the wider-bound baseline.

## GPU packets and HUD

A textured Gouraud primitive whose vertex colours are all identical becomes
a flat textured primitive during cooking. UVs, modulation, blend flags and
winding are preserved. Constant colour interpolates to itself, and these
textured packet types use the same dithering rule. Untextured Gouraud
primitives stay Gouraud because their dithering rule differs. Tests cover
triangles, quads, translucency, UVs and a one-channel colour difference.
This removes the GPU setup bottleneck around TRACK10/14 sections 388-390.

The HUD omits verified blank glyph packets while preserving their advance.
Short text runs use one DMA packet, with glyph commands placed in exactly the
previous reverse insertion order. Formatting and emission share a scratchpad
stack after world rendering. No HUD line or update is skipped. Per-object
back-face counts are derived from total, emitted, screen and depth counts;
this preserves profiling fields without incrementing the common rejection
case for each polygon.

## Validation boundaries

The compiler and SDK pins are unchanged. Newer-compiler, profile-guided,
register-allocation, extra culling and loop-specialisation experiments were
rejected when they regressed measured performance. Every accepted image goes
through the existing load-delay patch/proof and full scratchpad call-tree
checks. Linker checks retain the 32 KiB main-stack reserve.

The tests cover the current renderer and authored fly-through routes. Ship
physics, AI, weapons and other gameplay are not implemented. Different
future camera positions and gameplay workloads require fresh profiling;
original-console timing and the new scheduling remain unverified on hardware.
The global draw distance remains 48,000 world units.

## Budget for the rest of the game

The worst measured moving frame takes 577,954 CPU cycles, slightly above the
approximately 571,236 cycles available per VBlank. Display pipelining absorbs
that brief overrun. Even the heavy fixed TRACK11/276 view leaves only about
5,944 cycles (0.18 ms) before instrumentation differences. Whole-lap averages
are not a usable gameplay budget.

Future ship physics, AI, collision, weapons, effects, audio and UI must be
measured together with rendering. The next performance target is enough
worst-case CPU and GPU headroom for those measured workloads, while retaining
one fresh display per VBlank. Passing the current fly-through does not imply
that the missing game systems can be added without further optimisation.
