# Code overlays

RAM is the limit on this game: the race needs nearly all 2 MiB at once
(retained packet banks, the two frames, the track buffer, the race code).
Code the race never runs does not have to stay resident while it runs. The
frontend overlay takes the menus' code, the boot-only loads and the card
reader out of the resident image: they share their RAM with the race's ship
packet banks.

## How it works

| Piece | Where |
|---|---|
| Linker script, chunk extraction, disc packing | `host/wo-tools/src/overlay.rs` |
| Residency, reload, entries | `game/src/overlay.rs` |
| The region's race tenants | `render.rs` (`SHIP_BANKS`, `SHIP_LOD_BANKS`), `saves.rs` (`BUF`) |

**Link.** `cargo wo build` writes `build/wipeout.ld` from the pinned SDK's
`sdk/psoxide.ld` and links with it. The layout is

```
0x80010000  _start                (.text_head)
            the overlay region    (.front: marker, menus' code, then free room)
            resident code         (.text)
            overlay jump tables   (.front_rodata)
            data, bss
```

`.front` is declared before `.text`, so its rules (`overlay.rs`
`FRONT_TEXT`, by module name, and the entries by name) see their input
sections before `.text`'s catch-all. The region is part of `.text`'s bounds,
so the SDK's hazard patcher, scanner and stack guard prove it like any other
code; its jump tables sit outside those bounds. The region's size is a whole
number of 4 KiB pages, so resident code keeps the I-cache sets it would
have without the overlay.

**Tenants.** During a race the region holds the ship packet banks (both
frames, full and reduced models), rebuilt by `prepare_ship` at every race
start. In the menus it holds the overlay's code and, after it, the card
buffer. Tenants are linker-defined absolute symbols (`WO_SHIP_BANKS`,
`WO_SHIP_LOD_BANKS`, `WO_SAVES_BUF`) declared as `extern` statics in Rust:
the same code as a static, and no data symbol inside `.text`'s bounds in the
link map (the hazard tools would read one as a function).

**Entering.** `NOCROSSREFS_TO(.front ...)` fails the link if resident code or
data refers to anything in the region. Resident code enters through
absolute aliases of the entries (`WO_FRONT_CALL` for `wo_front_entry`,
`WO_FRONT_BOOT` for `wo_front_boot`), called by `overlay::enter` and
`overlay::boot_loads`. Code in the region may call anything resident.

**Reload.** The BIOS loads the region with the EXE, so the menus are there
at boot; `overlay::boot` hashes them first thing. `load_track` calls
`overlay::release` before the race writes its ships (`prepare_ship` asserts
it did). `overlay::enter` reads WORLD.PAK chunk 121 back into the region
when a race used it, checks the boot hash and flushes the I-cache. The build
cuts that chunk from the patched EXE (`front_code`, found by the region's
marker words, `lui $zero` no-ops) and packs it with every disc it masters,
PGO training discs included.

## Rules for code in an overlay

1. Nothing a race runs may live in the region. A function listed by
   pattern that resident code also calls fails the link with a
   "prohibited cross reference" error: keep it resident (narrow the pattern
   or move the function to another module).
2. Region code must not touch a race tenant (the ship banks), which only
   races write.
3. Data the menus keep across the reload must not live in the region: only
   the code is read back.
4. New menu-time scratch goes in `overlay.rs` `FRONT_DATA`, after the code.

## Adding an overlay (split screen, for example)

A second overlay needs a region whose tenants are idle whenever its code
runs: give it its own output section ahead of `.text` with its own rules,
entries and chunk, or share this region with code that never runs at the
same time (the menus never run during a race). Add a `NOCROSSREFS_TO` line
for the new section and a residency flag in `game/src/overlay.rs`.

## Cost

One chunk read (about 51 KB) when the menus open after a race, behind the
loading of the menu images. Nothing changes during a race.
