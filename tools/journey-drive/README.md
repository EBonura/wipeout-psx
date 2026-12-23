# journey-drive

A headless driver that plays the shipping WipEout disc with ordinary pad input, so a whole
race (or a whole championship) can be proven without anyone holding a controller.

It boots the disc on `emulator-core` (no window, no frontend), feeds port 1 one pad state per
vblank tick, and writes every tick's pad state to `tape.txt` and `press.spec`. The retained
frontend can replay a run exactly with `launch --press "$(cat press.spec)" --stop-at-poll N`;
the two agree (same race times, same Hall of Fame rows).

During a race it reads the live fleet and the loaded track out of guest RAM, rolls the real ship
physics (`game/src/ship.rs`, imported unchanged) forward for a few pad choices, and presses the
choice that gains the most road. It presses only the Modern layout buttons: R2 thrust, L1/R1
airbrakes, D-pad steer. Nothing is written to guest memory, no flag is set, no ship is spawned.

## Interpreter, not the native tier

The driver runs the plain interpreter, the same execution mode as the retained frontend's
`launch`. The AArch64 native tier (`WO_JIT=1`) is faster but is not cycle-identical on these
runs: a Rapier/Altima journey diverged from the interpreter by one controller poll within about
3000 ticks, which an open-loop `--press` replay then amplifies. With the interpreter the driver
and the frontend agree poll for poll (checked on 10357 ticks).

## Build

Needs the cooked `data/remote-atan.bin` (a normal `cargo wo build` creates it), and a
PSoXide-emulator checkout next to this repository at the revision your frontend was built from,
with its SDK materialised (`emu/crates/emulator-core`, `psoxide-settings`, `psoxide-jit`).

    CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR=/path/to/private/target cargo build --release

GPU cycles, the texture law and the stall attribution come from the emulator revision it is built
against, so compare two discs only with one binary. A disc whose track format version changed needs
a binary built from its own tree (the driver parses the track from guest RAM).

## Run

    journey-drive --cue "WipEout PSoXide.cue" --map wipeout-psx.map --out runs/NAME \
        --script journeys/NAME.script [--card-in IN.mcd] [--card-out OUT.mcd]

`--map` is the link map of the build on the disc (it supplies `PROGRESS` and the track buffer).
Script commands: `at TICK`, `wait N`, `press BTN[+BTN] [HOLD]`, `shot NAME`, `expect SYM OFF LEN VALUE`,
`peek`, `race NAME MAXTICKS [pre=cross] [k=v ...]`, plus `snap`/`eval` (in-process save state, used
for tuning) and `snapsave`/`snapload` (exploration only; a run that loads a snapshot has no
boot-to-end tape). `race ... pre=cross` presses Cross every 100 ticks while waiting for the next
race, which walks the results, points, table and Hall of Fame pages of a championship.

Memory cards: a card file is attached at boot; a manual SAVE through the menus is the only way
anything reaches it, and the next run starts from that file (cold boot, manual LOAD).
`cardin FILE` plugs a card in (`-` for an unformatted one) and `cardpull` takes it out. `cardtime NAME MAX BTN`
presses BTN to confirm a save or load, counts the vblanks from its first card command to its last and
saves a picture at the first write. `pull=N` takes the card out at write N; `drop=N` loses write N after the card
has acknowledged it.

Split-screen races: `race NAME MAXTICKS humans=2` accepts a fleet with two human ships, drives the lower-numbered
one through pad 1 and the other through pad 2 (`swap=1` reverses that), and finishes when both have completed
their third lap. The script attaches pad 2 first (`pad2`), and the second player's menu presses use `press2`.
`replay TAPE FROM TO SHIFT [retail] [shots=T1:T2:..]` feeds another run's `tape.txt` to this one (tape tick N at
this run's tick N + SHIFT); `retail` maps the MODERN thrust (R2) to the original's Cross, which is how the same
inputs are put through a retail disc for a side by side.

Race parameters for stress: `wild=SEED` holds a random pad for a while, over and over, between stretches of the
pilot's own driving; `arms=N` hands each human the next weapon every N ticks and fires it, and has one remote ship
fire. With both, a race fails as soon as the program stops itself (`__psx_rt_fault_count`). A `wild` race that has not
completed its laps when its ticks run out is not a failure.

Race parameters for framing weapons (all off by default, and none changes what a normal journey presses):
`fire=N` taps L2 (MODERN fire) for 3 ticks every N ticks, `chase=T` taps Triangle once T ticks after the race
starts (chase camera), `shots=T1:T2:..` saves a frame at those absolute ticks, `minelog=1` logs the mine
lights' model colours (`mine_lights::MODEL_RED`) whenever they change. The same race on two discs lands on the
same ticks, so `shots=` pairs frames from a build with a change and one without.

## Single-player frame pacing

After a US build, build the driver in release mode and run the following
from the repository root with a fresh output directory.

```sh
cargo build --release --manifest-path tools/journey-drive/Cargo.toml
JOBS=3 bash tools/journey-drive/lap-matrix.sh /tmp/wo-laps build/wipeout-psx
```

The 28 boots use the menu unlock chord, then steer the first lap of a
single race on each circuit in both classes and both views. Each directory
includes the selected circuit, READY and racing screenshots. Check these
when boot timing or controls change. A completed lap alone cannot prove
the intended selection. Circuit numbers follow the menu, starting at zero.

Each race writes a separate cadence CSV with one sample per active racing
VBlank, including the approach to the line. A change of display origin
counts as a flip. The lap column is the maximum lap reached, starting at
-1 before crossing the line. The summary reports misses, longest sequence
of missed flips and estimated FPS using 33,868,800 / 571,237 Hz. A perfect
NTSC run is about 59.29 FPS. Look for zero misses on every route. This
sample leaves later laps, combat stress, split screen and hardware to test.

Run `bash tools/journey-drive/compare-laps.sh BASELINE CANDIDATE` with
two matrix directories. It compares missed refreshes per tick before
rounding and checks the longest repeat for each route. Exit status 1
indicates a slower route or a longer repeat, and 2 indicates invalid
input. A higher weighted average cannot mask a slower camera view.

For a quick rejection, set `LAP_BASELINE` to a complete matrix directory.
Each finished race uses the same comparison as the final matrix. On a
regression the remaining queued races are skipped, active races finish,
and the command exits with status 1. A partial run retains the individual
rows and a `regression` marker and never writes `summary.csv`. A passing
run still needs all 28 boots. Leave the variable unset to measure every
route even after a regression.

## Replay one pilot on both discs

Live steering can change when the driver samples a ship partway through an
update. To isolate that effect, reuse one completed US lap matrix route
with two fresh boots. From the repository root, give the control disc first
and choose a new output directory.

```sh
tools/journey-drive/target/release/journey-drive locked \
    /tmp/wo-laps/venom-3-chase control/wipeout-psx.cue \
    build/wipeout-psx.cue /tmp/wo-locked
```

On a host with two free cores, add `--parallel` immediately after
`locked` to run the two boots concurrently. Each interpreter has its own
console state and blank card. Both read the same input tape. Output files
and checks are identical in either mode. The default remains sequential
for hosts already running several laps at once.

The interpreter replays every word of `tape.txt` from boot. The first word
produces tick 1. The measured interval comes from `lap-cadence.csv` and
must reach the last input tick. An incomplete trace, gap, malformed mask
or changed control flip invalidates the comparison. Leave `WO_JIT`,
`WO_DIGITAL` and `WO_STALL` unset. The two original input files are copied
into the output directory so the run can be repeated.

`summary.txt` reports misses, longest repeat, FPS and image alignment.
`exact` counts ticks with identical display dimensions and RGBA hashes.
`off_by_one` counts additional trial images matching either adjacent
control tick. `frames.csv` records masks, flips, cumulative controller polls
and hashes at every measured tick, including repeats. A zero exit status
means the measurement completed. Check for image drift before attributing
a timing change to the same scene. A fixed tape can miss a corner or finish
early on another disc. Keep the live 28-route comparison as the release gate.

Run the input and alignment tests with
`cargo test --locked --release --manifest-path tools/journey-drive/Cargo.toml --test locked`.

For the full host suite, point the imported game tests at a cooked track.
From the repository root after cooking the US disc, run

```sh
WO_WEAPON_TRACK="$PWD/data/tracks/chunk_1.wot" \
    cargo test --locked --release --manifest-path tools/journey-drive/Cargo.toml
```

The wall tests capture sound callbacks in a per-thread queue. They check
the event order, positions and volume values without playing audio.
The separate billboard pixel test below needs the complete track set.

## Full card regression

Run from the game repository root after the US manual-save-reload journey.
Use its card snapshot containing file A in the first block. The test creates
a new directory and writes only disposable copies.

```sh
rustc --edition 2021 tools/journey-drive/full-card.rs -o build/full-card
build/full-card tools/journey-drive/target/release/journey-drive \
    build/wipeout-psx.cue build/wipeout-psx.map \
    "$RESULTS/wipeout-manual-save-reload/cards/card-step-044.mcd" build/full-card-results
```

A card full of unrelated files, cancelling an overwrite and trying a different
name must leave every byte intact. Confirming replacement must change only
the first data block. Inspect foreign/picker.png, cancel/confirm.png and
rename/result.png for clipping and overlapping labels. The test compares
card contents and does not simulate a power cut.

## Billboard pixel checks

After cooking the US disc, run this from the repository root.

```sh
cargo test --locked --release --manifest-path tools/journey-drive/Cargo.toml \
    --test billboards -- --ignored --nocapture
```

This reads the 14 resident track tables and their matching VRAM uploads
for both original and remastered textures.
For each nonzero horizontal cut it compares the original and trimmed GP0
quads at three heights at the centre and both edges of the viewport. Each comparison covers
all 320 × 240 output pixels. A missing texture or a blank centred comparison
fails the test. This isolates sampling from the racing line, which can
change when an optimisation changes the number of displayed frames.

For each complete window size (60 or 300 refreshes), the locked summary
shows the trial's highest repeat count and its first starting tick.
`extra_repeats` measures the largest increase over the control at matching
ticks, even when the lap average improved. `extra_first` gives the first
start with that increase, or `none` if no window got worse.
