# wipeout-psx

> **Largely written with agentic coding.** I direct the agents and test their work in two places: PSoXide's emulator, which profiles every cycle, and a real PlayStation, which shows me where the emulator is wrong. Working between them is where the accuracy and the speed come from. [How PSoXide is built](https://ebonura.github.io/PSoXide/how-its-built/)

**WipEout, Rebuilt with PSoXide.** WipEout (1995), rewritten in Rust for the
original PlayStation on the [PSoXide](https://github.com/EBonura/PSoXide)
SDK, aiming at 60 fps.

This is a bring-your-own-disc project. The build reads the game's data from
your own copy of the original WipEout (USA) disc and cooks it into `data/`,
which is never committed. No Psygnosis or Sony data is in this repository;
the remastered textures are computed from your disc when you build
([docs/TEXTURES.md](docs/TEXTURES.md)).

## Status

WipEout, rebuilt for the original PlayStation, running at 60 fps in one
player and 30 fps in two-player split screen (horizontal or vertical).
Everything is the original game's, cooked from your own disc, plus a set of
additions that are all on by default and can each be set back to the
original's behaviour in ENHANCEMENTS (below).

- The original's frontend: title, pages, circuit pictures and loading
  screens; single race, time trial, championship with lives, qualification
  and class unlocks (Venom, Rapier, Firestar); five-name best-time tables
  and name entry; memory card saves.
- All 14 track folders on one disc, loaded at run time from `WORLD.PAK`;
  the original's sound effects, voices and engine mix; the soundtrack as
  XA-ADPCM song files inside the disc.
- Two-player split screen on one console, with each player's own team and
  pilot.
- The original's intro movie, skippable with Start or Cross (see Build).
- The race simulation, ship control, AI, collisions, weapons and sound mix
  follow the original's source; see [provenance](docs/PROVENANCE.md) for
  what that means for reuse of this code.

`docs/STATUS.md` and the performance manifests are the history of the
renderer's development and are kept as such; `docs/GAMEPLAY.md` is a
reference from the start of the gameplay work. Nothing here has run on a
console yet.

## First build from your disc

You need the original **WipEout (USA)** disc, product code **SCUS-94301**,
dumped the Redump way: a `.cue` file next to its `.bin` files (Track 1 is the
data, Tracks 2 to 9 are the music). A single `.bin` with one `.cue` for the
whole disc passes the check too, but the soundtrack is only extracted from
the separate-track layout (with one file, build with `--no-music`). This is the disc the game ships against; the European
and other releases are not accepted, and neither are `.iso` files or
re-encoded images, because they cannot be checked.

Before reading anything the build computes the SHA-1 of Track 1 and compares
it with the Redump entry for the US disc
(`a796fb38cc98620e3ce793ce3788e5f186a34f67`). If it does not match, it stops
and tells you which disc it expected.

Use Git and rustup. Clone both repositories with their full history. The
profile looks up the exact source it was measured against. A ZIP or a shallow
clone can fail even with the correct game disc.

~~~sh
git clone https://github.com/EBonura/PSoXide.git
git clone https://github.com/EBonura/wipeout-psx.git
cd wipeout-psx
rustup show
cargo wo build --no-publish --disc "/path/to/WipEout (USA).cue"
~~~

Replace the quoted path with your CUE. The builder remembers it in
`.wopsx/disc.txt`. Open **build/wipeout-psx.cue** with the BIN beside it.
Keep `--no-publish` on test builds to protect your installed copy.

For performance comparisons, look for **pgo: built variant profi+order**
in the normal build log. This confirms the compiler used the recorded
profile and the linker applied the saved function order. A warning that
the game was built **WITHOUT the PGO link order** means the build used
a fallback. Keep that result separate from ordered builds.

<details>
<summary>Refreshing the profiles after changing the game or SDK</summary>

First run the disc build above to convert the original assets. Point
`PSOXIDE_FRONTEND` at the PSoXide emulator's release frontend, with its
matching emulator binary beside it. From the game repository, run

~~~sh
export PSOXIDE_FRONTEND="/path/to/PSoXide-emulator/target/release/frontend"
cargo wo pgo-refresh
cargo wo build --no-publish
~~~

Training updates the files in `pgo/`. The normal and pollstep builds
share a sample profile and have separate layouts. Telemetry trains on
its own instrumented code. Training presses Cross at READY and checks for
ship code in the recorded layout before replacing the telemetry profile.
For a capture, run `cargo wo profile --out captures/my-baseline` with a
new output directory. READY markers are excluded from race timing.

If only the normal link order is stale,
`cargo wo pgo-refresh --layout-only --only normal` keeps the existing
sample profile. Rebuild and check the log before comparing frame times.

</details>

What the build reads from the disc: the data files of Track 1 (tracks,
ships, textures, menus, sounds, the intro movie, the credits, and a few
tables and timings from the game's executable) and the audio tracks, which it
encodes into the soundtrack. It turns them into `data/` and `build/`, both
ignored by git, and writes a playable disc image for you. Nothing from your
disc is uploaded or redistributed, and none of it is in this repository.
The disc image the build writes contains the game's data, so it is for your
own use, like the disc you started from.

The European v1.1 disc is accepted only by `cargo wo build --comparison-pal`,
a PAL port used for comparisons that is never published.

## Build

Needs the pinned nightly (`rust-toolchain.toml`) and a PSoXide checkout next
to this one (`../PSoXide`) containing both the guest and host texture cooker
revisions in `sdk.lock.json`. The build verifies the host module by SHA-256. The
build driver is `host/wo-tools`; `cargo wo` (an alias in `.cargo/config.toml`)
runs it from the repository root.

```sh
cargo wo build --disc "/path/to/WipEout (USA).cue"
```

No Python or MIPS binutils: the hazard patch, scan and stack guard are the
pinned SDK's Rust `tools/psoxide-hazard`, built from `.psoxide` like the
rest of its tools.

The disc path is remembered in `.wopsx/disc.txt`, so later builds are just
`cargo wo build`. Every track is cooked onto the disc. The
result is `build/wipeout-psx.{bin,cue}`; `make run` builds and opens it in
the PSoXide GUI.

Unless you pass `--no-publish`, a normal gameplay disc build also refreshes
`~/Downloads/ps1 games/WipEout PSoXide.{bin,cue,exe}`. Open that CUE to play
the latest build. Telemetry and renderer benchmark builds leave this playable
copy alone.

The soundtrack is encoded from the eight CD-DA tracks of your own disc into
two XA-ADPCM song files (`MUSIC1.XA` and `MUSIC2.XA`, 37.8 kHz stereo, four
songs interleaved in each, kept in `build/music` between builds) and
mastered inside the data track, so the disc is one BIN and one CUE of about
170 MB.
Music extraction currently supports the tested separate-track CUE;
`--no-music` builds a data-only disc from other image layouts.

The intro movie (`WONTSC.AV`) is copied from the disc as it is (its raw
sectors become `INTRO.STR`, mastered with its XA audio) and decoded at run
time by the SDK's streaming player; a disc image without it builds a game
without the intro. TEXTURES needs both texture sets on the disc, which the
build cooks unless `--no-texture-pack` is passed.

## Profiling

```sh
cargo wo profile --out captures/my-baseline
```

Builds a separate telemetry image and captures stages, counters, CPU/GPU
logs and screenshots. See [docs/PROFILING.md](docs/PROFILING.md) for the
measurement rules, chart command and SDK survey.

## Controls

CONTROLS in ENHANCEMENTS picks the layout. MODERN (the default): R2
accelerates, L2 fires, L1 and R1 are the air brakes (both together brake
straight), Triangle changes the view, Square held looks back. No button
does two jobs. CLASSIC is the original's preset A: Cross accelerates, Circle
fires, L2 and R2 are the air brakes (L1 and R1 too), Triangle changes the
view, Square looks back. In both, the D-pad and the left stick steer and
pitch, Start pauses, Select skips to the next song. Digital pads work too.
The player who paused controls the menu. Use Up and Down to choose,
Left and Right to change the CD track, and Cross or Start to select.
Restart and Quit default to NO. Triangle cancels the question. See [all controls](docs/GAMEPLAY.md#controls).

## Saving

After a new record or championship unlock, the next visit to the main
menu offers SAVE PROGRESS. NOT NOW keeps the changes in memory. SAVE DATA
opens the file picker. Only confirming a save writes to the card. SAVING
stays on the screen until the write is done. On a full card, replacing a
file removes the old copy before writing the new one.

## Options

ENHANCEMENTS (OPTIONS in the menus, then ENHANCEMENTS, or the pause menu
over a paused race) lists what this edition adds to the original. The page
shows seven lines at a time over a box that says what the chosen setting
does at its current value and what the 1995 game had. Each setting can go
back to the original's behaviour, and the choices are saved on the memory
card with the rest (SAVE DATA; nothing is written to the card on its own).
On the HUD SIZE line a sample of the race HUD shows behind the page at the
size the line reads.

**Credit.** The ENHANCEMENTS page and the idea of an option for each
departure from the original took their inspiration from WipEout Phantom
Edition. None of its code or text is used here; everything in this
repository for these options is written from scratch.

| Setting | Choices | Default |
|---|---|---|
| CONTROLS | MODERN, CLASSIC (the original's preset A) | MODERN |
| RUMBLE | OFF, ON (DualShock in analog mode: hit, crash, boost; each player's own pad in two players; not yet run on a console) | ON |
| DEFAULT VIEW | COCKPIT (the original's), CHASE | COCKPIT |
| SCREEN SHAKE | ORIGINAL, LOW (a third), OFF | ORIGINAL |
| SHIP TRAILS | ON, OFF (the original has none) | ON |
| SHIELD | ENERGY, ORIGINAL (the original's bubble) | ENERGY |
| HIT CONFIRMATION | OFF, ON (a knock and a white marker on the ship when a shot you fired hits a rival in view; not for mines, ships out of view or hits a shield takes; on a split screen the marker shows in the half of the player who hit) | ON |
| WALL COLLISION | 2097 (a wall takes the speed along it, throws the ship off and swings its nose away, as WipEout 2097 does), ORIGINAL (the 1995 bounce) | 2097 |
| HUD SIZE | DEFAULT (the original's in one player, small on a split screen), ORIGINAL, SMALL | DEFAULT |
| HUD OFF | OFF, ON (the dial, weapon, lap, position and clock are hidden) | OFF |
| DISTANT SHIPS | REDUCED model beyond a distance, FULL (as the original draws them) | REDUCED |
| MENU FX | ENHANCED (animated menus), ORIGINAL (static) | ENHANCED |
| TEXTURES | REMASTERED (computed from the disc's own at build time, see docs/TEXTURES.md), ORIGINAL (the disc's own) | REMASTERED |
| BRIGHTNESS | five steps darker or brighter | DEFAULT |
| SCREEN X, SCREEN Y | move the picture up to 16 pixels each way | CENTRE |
| SPLIT SCREEN, SPLIT FOV | the two-player layout and field of view | HORIZONTAL, DEFAULT |
| RANDOM MUSIC | ON (each race starts a random song, unless CD TRACK has one chosen), OFF (the menu's song goes on) | ON |
| PRESS TO CONTINUE | OFF, ON (a READY screen waits for X once the track has loaded) | ON |
| MUSIC VOLUME | 0 to 10 (10 is the original disc's full music level; moving it hands the music page's balance slider back to the two levels) | 10 |
| EFFECTS VOLUME | 0 to 10 (engines, weapons and voices; moving it hands the balance slider back too) | 6 |
| UNLOCK ALL | OFF, ON (Rapier class and Firestar open; what was won is kept) | OFF |

TEXTURES takes effect from the next race (and the menus' circuit pictures
from the next time the menus load). A build can leave the remastered copy
out with `--no-texture-pack`; the option then has nothing to switch to.

Use `cargo wo build --features ""` for the renderer fly-through
(Up/Down changes camera speed, Start pauses).

## Layout

- `host/wo-cook`: disc reader (ISO 9660 on MODE2/2352), LZSS and TIM
  decoding, track and PRM conversion, VRAM placement.
- `shared/wo-format`: the cooked layout, shared by the cooker and the guest.
  The guest reads it in place with no parsing.
- `shared/wo-race`: deterministic simulation shared by PS1 and host verification.
- `game`: the PS1 guest, gameplay menus, cameras, HUD and rendering.
- `tools/race-check`: host race matrix using disc-derived cooked roads.
- `host/wo-tools`: the build driver (SDK hydration, cook, compile, hazard
  patch and proof over the link map's `.text`, disc mastering) and the
  measurement tools (`cargo wo --help` lists them).

## Licence and provenance

This code is shared for non-commercial use only, matching the terms of
[wipeout-rewrite](https://github.com/phoboslab/wipeout-rewrite), from which
the race simulation, AI and weapons are partly derived, and the same
modules follow the original's source. It is not under an open-source
licence. [docs/PROVENANCE.md](docs/PROVENANCE.md) gives the
origin of each module.

Original game data (tracks, textures, sounds, music and FMV) is not included.
The build cooks it from your own disc, including the remastered textures,
which are computed from it at build time. Screenshots of the game (test
goldens, launcher pictures) are not included either
([tests/golden/README.md](tests/golden/README.md)).
