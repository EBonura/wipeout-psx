# Gameplay reference (2026-09-30)

The default build is playable. This page is a reference written on
2026-09-30 for the combined simulation, ships, effects, menus and HUD
workload, and parts of its tables are out of date (the frontend,
championship, options, records and sound have since been rebuilt after the
original). The origin of each module is in [PROVENANCE.md](PROVENANCE.md),
which is the authority; this page does not override it.

Provenance in short: the renderer, frame loop, cooker, cooked formats, build
tools and mastering were written for this project. The race simulation,
ship control, AI, collisions, weapons and sound mix are NOT independent
work: they were first transliterated from phoboslab's unlicensed
wipeout-rewrite and then rewritten to follow the leaked WipEout source
(`WIPESRC`) directly, in its integer units. Those modules are derived from
that source and from the rewrite. Game data comes only from the user's own
disc at build time.

## Systems present

| System | Reference behavior | Work still needed |
|---|---|---|
| Race flow | Three-second countdown, eight racers, three laps, grid order, position, lap/best/race timing, results with continuing rival finishes | Retail timing and finish classification comparison |
| Selection | Single race/time trial, four teams, two pilots per team, Venom/Rapier | Runtime track selection, class unlocks and championship |
| Handling | World momentum, full chassis yaw, team grip/slip, airbrakes, pitch/bank, floor suspension and ballistic departures | Retail handling and pitch/aero calibration |
| Contacts | Authored quad walls/floors; world-space ship separation and relative-velocity impulses across sections | Swept hull contacts, retail collision/damage calibration |
| Recovery | World-space free fall triggers a two-second rescue delay, then returns to the local floor without awarding progress | Rescue craft visuals and retail rescue placement/rules |
| Rivals | Seven opponents with lane/bend anticipation, team parameters and weapon use | Racing lines, overtaking and difficulty calibration |
| Pads | Pickup/boost bounds cooked from marked base faces, lane checks, one activation per crossing | Polygon-accurate tests, visual pickup state and retail respawn rules |
| Combat | Rockets, seeking missiles/lock, five-mine batches, shield, turbo and traveling shockwave | Retail speeds, ranges, damage, targeting and effects |
| Effects | World projectiles/mines, explosions, shield marker and target bracket | Original weapon meshes, trails, translucency, engine exhaust and camera response |
| HUD | Retail DR fonts, native weapon icons and speedometer outline; observed lap/record, position, central weapon and bottom clock/gauge layout; countdown/GO | Persistent lap records, exact spacing/color comparison and gauge calibration |
| Cameras | Chassis-oriented cockpit by default; damped chase rig; position/orientation interpolation between 30 Hz states | Measured retail lag, shake and camera settings |
| Menus | Independent frontend scene, native selection fonts and rotating pilot, frozen pause copy, 2D results | Original artwork/menu flow, championship, options and records |
| Sound | Original eleven soundtrack tracks as XA-ADPCM, Select skip, drive position tracking; synthesized engine tone/event beeps | Original VH/VB effects/voices, frontend music/volume options and full-disc loop validation |

Craft position, momentum and facing evolve in world space. Road frames are
used for local navigation, AI and diagnostics; they no longer prescribe the
ship's trajectory. Actual floor footprints determine support and branch
membership, and missing support causes ballistic travel without a jump-flag
kick. Heading is not capped relative to the road. The chassis, momentum and
camera can therefore respond independently.

Constants remain provisional: passing host races establishes robustness,
not the retail feel. Team tuning, aero/pitch, suspension, AI, combat and
alternate-route lap/checkpoint qualification still need direct comparison
with retail observation. The simulation modules follow the leaked original
source (see the provenance note above and PROVENANCE.md), so they are
derivative; only the renderer and tooling are original to this repository.

The eight original pilot meshes and textures come from `COMMON/ALLSH`.
Texture conversion preserves authored UVs and reconstructs sampling outside
a TIM rectangle from the native source atlas. Ship texture/orientation
parity still needs direct comparison with the retail game.

The [published manual](https://www.bestoldgames.net/download/games/wipeout/wipeout-dos-manual.pdf)
provides the high-level race and weapon rules used for the reference. Console
controls and retail tuning need PS1 observation. No original binary or C
file is linked or included: the Rust modules reproduce the original's
logic, which is a derivative of it (PROVENANCE.md).

## Controls

| Input | MODERN (default) | CLASSIC (the original's preset A) |
|---|---|---|
| Menu D-pad | Select a row/change its value | same |
| Start | Pause or choose the highlighted pause item | same |
| Accelerate | R2 held | Cross held |
| Fire | L2 | Circle |
| Air brakes | L1 left, R1 right (both: brake straight) | L2 or L1 left, R2 or R1 right |
| Steer, nose up/down | D-pad or left stick | same |
| Camera | Triangle: cockpit/chase | same |
| Look back | Square held | Square held |
| Select during race | Next music track | same |
| Pause D-pad | Up and Down select, Left and Right change CD track or answer | same |
| Pause Cross or Start | Choose the highlighted item. Restart and Quit ask first | same |
| Pause Triangle | Cancel the restart or quit question | same |

In split screen, the player who paused controls the menu.

CONTROLS in ENHANCEMENTS picks the layout. The stick is read as a switch (a
direction past a dead zone), like the D-pad: the ship's handling is the
original's, which answers a direction held, not an amount.

Time trial runs one ship and disables weapon collection. Single races offer six
circuits plus Firestar once unlocked. Championship wins unlock Rapier
and then Firestar.
The title screen reads **Rebuilt with PSoXide** under the logo.

Normal gameplay disc builds refresh `~/Downloads/ps1 games/WipEout PSoXide.cue`
and its adjacent data and executable files (the music is inside the BIN as
XA-ADPCM). Telemetry/fly-through builds leave that copy alone. Open the CUE
for music; a bare EXE has no mounted drive. The tested separate-track retail
CUE is supported; `--no-music` is available for data-only builds.

The HUD now uses the actual disc artwork and the retail layout observed in
the headless European v1.1 game. The previous black-panel ASCII HUD was a
debug overlay. Selection/pause/results remain provisional. Selection renders an independent
scene with a rotating pilot model at nominal 60 Hz; pause reuses the frozen
race image. Original backgrounds, selectors and retail menu flow are still
needed. Results cadence has not yet been captured.

## Build and validation

```sh
cargo wo build --track 02
cargo test --manifest-path shared/wo-race/Cargo.toml
cargo test --manifest-path host/wo-cook/Cargo.toml
cargo run --release --manifest-path tools/race-check/Cargo.toml -- data
python3 tools/check_gameplay.py --out local/gameplay-verification
cargo wo profile --out captures/gameplay-reference --track 11 \
  --features benchmark-race --frames 18000 --steps 15000000000
```

`benchmark-race` uses the same race core, an AI input for the player and
one simulation tick per two rendered frames. Normal gameplay uses the
VBlank clock with bounded catch-up. Benchmark results are not evidence that
normal gameplay maintains its real-time clock under missed frames.

Renderer-only profiling remains available with `--features ""` and retains
its existing route/camera. Keep its cadence claims separate from gameplay.
Draw distance remains 48,000 world units.

Gameplay uses the existing 40K-word dynamic arena for ships/effects and a
128-entry grid cache. Renderer-only builds retain the 512-entry cache. These
memory choices preserve geometry and the draw distance while fitting the
new systems within the PS1 RAM limit. Streaming assets is still necessary
for track switching and the original sound bank.

Validation evidence is stored locally under `local/gameplay` and
`captures/gameplay-*`; no disc assets or captures are committed. The host
race matrix covers all 14 folders, four teams, both classes and both modes
(224 complete races). It verifies progress, timing, valid road coordinates,
bounded projectile pools and world coordinates. This is simulation coverage,
not an all-map gameplay cadence or retail parity claim.


The historical TRACK11 reference capture predates the current HUD/music and
world-motion implementation. It completes the player's three laps
and all rival finishes. Its racing-only span measures 58.38 fps with 197
missed VBlank slots, a 705,886-cycle CPU peak and zero arena overflows.
The full 17,999-frame race/results capture averages 58.65 fps. These historical figures
do not describe the current executable or pass the nominal 60 Hz gate. The
latest controller/menu measurements are in the handling evidence manifest.
See [STATUS.md](STATUS.md#combined-gameplay-baseline) for evidence and limits.
