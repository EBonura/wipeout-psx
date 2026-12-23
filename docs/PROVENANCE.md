# Provenance

Game data comes only from the user's own disc image, at build time. No
Psygnosis or Sony data is in this repository. The remastered textures are computed
from that image by the cooker at build time ([TEXTURES.md](TEXTURES.md)); no
image made from the original art, and no screenshot of the game, is committed.

## Gameplay follows the original source

The race simulation was first transliterated from
[phoboslab/wipeout-rewrite](https://github.com/phoboslab/wipeout-rewrite), a
C reimplementation of WipEout (Manny's choice on 2026-10-01). On 2026-10-02
Manny asked for the game to play like the PlayStation original, so the
simulation was audited against the leaked WipEout source (`WIPESRC`, the
PlayStation code as adapted for the 1996 PC port; its `#if PAL` branches
and literal values are the PlayStation's, its `FR60`-style frame-rate
variables give the NTSC values at 30 fps) and each system was rewritten to
follow it. Those modules now follow the original's code directly, in its
integer units and truncations: they are derived from that source, not
clean-room code. Where the rewrite's structure or names survive, they are
noted below.

| Rust module | Original source it follows | Rewrite still followed for |
|---|---|---|
| `game/src/ship.rs` player control and track reaction | `CONTROL2.C` (`UpdatePlayerShipNorm`, `...NormStart`), `DYNAM.C` (`shipTrkReaction`), `PAD.C` (`SetBrake`) | field names |
| `game/src/wall.rs` wall contacts | `COLLIDE.C` (`Ship2Track`, `NoseCollision`, `WingCollision`, `CheckPolygonCollision`) | |
| `game/src/ship.rs` ship against ship | `COLLIDE.C` (`Ship2ShipCollision`, `collideLineToPlane`) | |
| `game/src/ship.rs` remote ships | `CONTROL2.C` (`UpdateRemoteShip` and its strategies) | |
| `game/src/ship.rs` rescue, `game/src/droid.rs` | `DROID.C`, `DYNAM.C` (off-track test, `GetTargetPos`) | |
| `game/src/ship.rs`, `game/src/race.rs` laps, places, grid | `HUD.C` (lap line, progress, places), `RACECTRL.C` (section numbering), `SHIPS.C` (`loadShipData`, grid, team and remote tables, `SetSpread`) | |
| `game/src/world.rs` section search | `SEARCH.C` | |
| `game/src/weapons.rs` | `WEAPON.C`, `WEAPON.H` | |
| `game/src/audio.rs` mix, engines, reverb, crowd, pause | `SOUND.C` (`AdjustEngineSound`, `AdjustRemoteEngineSound`, `PlayDirectionalNote`, `AdjustCrowdSound`, `UpdateNotes`, the reverb set-up), as the disc runs them (below) | the voice and loop layout |
| `game/src/psx.rs` | `UTILS.C`, `COLLIDE.C`, `DYNAM.C` helpers, and the SDK's `rsin`/`rcos`/`SquareRoot0` as measured on the disc (below) | |
| `game/src/race.rs` attract cameras and chase lift | `CAMERA.C` (core commit 1c6607e) | the other cameras (`camera.c`) |
| `game/src/particles.rs` (trails, explosions) | `EFFECTS.C` (core commit 0f3ef34) | |
| `game/src/play.rs` start gantry lights | `EFFECTS.C` (`ColourStartBoom`), `CONTROL2.C` (its count) | |
| `game/src/hud.rs` (speedometer bars and scale) | | `hud.c`; the race HUD layout and the thrust bar's colours were measured from retail frames |
| `game/src/menus.rs`, `game/src/main.rs` (circuit/pilot tables, championship points) | `SHIPS.C` grid persistence | `game.c`, `main_menu.c` |
| `host/wo-cook/src/main.rs` `circuit()` | `SHIPS.C` (`startLinePos`, `behindSpeed`, `SetSpread`) | sky offsets (`game.c`) |
| `host/wo-cook/src/track.rs` | `RACECTRL.C` (section numbering) | texture order (`track.c`) |
| `host/wo-cook/src/sound.rs` (sample split, filter clamp) | | `sfx.c` |

Three values come from the SDK as the original runs it, measured rather
than read: the sine lookup (`rsin`: odd, a 1024-entry table read back from
its far end in two quarters), the `SquareRoot0` table root, and the
`GetTargetPos` cosine rule (kept with its sign slip and 32-bit wrap). They
were investigated by replaying the European v1.1 disc's player-ship frames,
read from its RAM in a headless PSoXide run. This does not establish whole-game
parity or NTSC retail confirmation. The tables in
`psx.rs` are generated from their formulas, not copied.

Where the PC source and the European disc differ, the disc's code was read
from its RAM in the same headless runs and followed: the sound's
`sampleLevel` (one-shots keyed at 8190, and `SetVolume` scaling every
engine loop by 8190 of 0x3FFF, which the PC source drops), the pause fade
and the crowd (`UpdateNotes`, `AdjustCrowdSound`, stands named `lost`), the
start gantries' light colours (`ColourStartBoom`, `ResetStartBoom`), no droid
siren at the start (the disc's `UpdateDroidStart` plays none), and the HUD
showing lap 0 and no clock before the first line crossing.

Shipping permanently uses the NTSC values (the `#else` branches) at 60 Hz
video and 30 Hz simulation. The opt-in `pal` feature is comparison-only,
at 50 Hz video and 25 Hz simulation. Shipping builders reject it. The
European disc's `#if PAL` branches differ in:
the remote ships' in-sight delay (83 against 200), the weapons' lifetimes
(mine 350 against 450; rocket, missile and shield 150 against 200; electro
bolt 100 against 140; reverse control 50 against 60; special 300 against
400) and the remote ships' weapon delay (33 against 40).
Frame-rate constants are in `game/src/rate.rs`.

## Regional confirmation still required

The installed-source projection scores 327184 exact, 149462 mismatching and
269418 unsupported words against the fixed 746064-word PAL retail corpus.
That is an NTSC-configured host projection against PAL data, not NTSC retail
parity. The separate PAL comparison trial scored 437117 exact words and was
never installed. Future comparisons must be PAL versus PAL and NTSC versus
NTSC, with independent disc revision, layout, inputs and output roots. The
target is 100 percent NTSC retail parity when the US disc is available;
PAL remains a crosscheck. Unsupported words remain in the denominator.

| Rule family | Status |
|---|---|
| Championship strict-lead unlock eligibility | needs NTSC confirmation |
| PAL pickup selector and head-to-head selector branch | needs NTSC confirmation |
| PAL-derived arithmetic helpers and remote angular lookup | needs NTSC confirmation |
| Native GetTargetPos cosine call and target projection | needs NTSC confirmation |
| Native time-trial and head-to-head ship contact dispatch | needs NTSC confirmation |
| Native fleet-wide axes/section/side prepass, ordinal live rival flags/counts, leading-human progress with serial tie, ownShip steering/targets and reference-identity autopilot; local two-human head-to-head ownership is an adaptation, global BIOS RNG sequence unverified | needs NTSC confirmation |
| Native head-to-head weapon lock and hit eligibility | needs NTSC confirmation |
| Native homing weapon heading/pitch ratio lookup and projectile final-flight collision pass after count-zero model release; global BIOS RNG and full projectile rendering remain unverified | needs NTSC confirmation |
| Human rocket/missile hit roll then signed ahdg draw/store; native global RNG sequence remains unverified | needs NTSC confirmation |
| Native weapon IDs, two-player reverse/SPECIAL pickups, shared bolt models and human combat-counter ownership; fixed effect-slot reuse and allocation-dependent RNG draws | needs NTSC confirmation |
| Shield record/model allocation, protection and successful-expiry ownership | needs NTSC confirmation |
| Weapon2Mine record-zero clear, retained positions, model release and shared model poses | needs NTSC confirmation |
| Native local-human finish-to-results delay and finish-loop ownership | needs NTSC confirmation |
| Native local-human finish camera handoff after the final crossing | needs NTSC confirmation |
| Native two-human finish verdict from race positions, waiting for the other human | needs NTSC confirmation |
| Negative explosion-record lifetime, unsigned effect counts and30-allocation early return | needs NTSC confirmation |
| PAL-observed audio, gantry, droid and HUD rules listed above | needs NTSC confirmation |
| Regional rates, countdowns, weapon durations, input counters and record clocks | confirmed against SCUS_943.01 (thrust, brake, pitch, stall, countdown, weapon, demo, ending and sound-note literals); title wait, menu idle and results delay are not settled by the executable |
| PAL airbrake opening/closing step of 38, shipping NTSC step retained at 32 | confirmed: SCUS_943.01 steps by 32 |
| Native attract credits roster, spacing, selection and lifetime | read from SCUS_943.01: 20 groups, 1600 steps, 1200-pixel origin, the same three demonstration circuits |
| Native unsigned lap-byte wrapping, owner crossedLine and outer HUD progress ordering after all ship callbacks, non-owner finish flags and progress-ordered simultaneous finishers | needs NTSC confirmation |

Attract credits cook the reviewed PAL executable's native 23 groups and
70 names, including music licensing, rather than the expanded PC roster. The cooker also reads the US
executable (`SCUS_943.01`), whose roster is 20 groups and 38 names.
The native remainder-five selector, centered small-font colors and
16/12-pixel spacing with 90-pixel final group gaps guide the shared overlay.
Selection seeds BIOS randomness once from the startup vblank count and
draws once per demonstration from the shared gameplay BIOS owner.
Exact native sequence parity remains partial: startup seed timing and the
original render draws and other choice scheduling remain unresolved. The native countdown is 2250 simulation
steps, 90 seconds at PAL's 25 Hz. NTSC source's 75 * 30 gives the same count,
75 seconds at shipping 30 Hz; **needs NTSC confirmation**. The fixed
1850-pixel scroll origin is geometry, not a PAL video-rate default.
Ordinary demos retain their shipping 30 seconds. Both demo forms suppress
lap records and result pages and return to the title on timeout or input.

The remote driver's heading and pitch now use the SDK ratio lookup at its
three existing angle calls. Player steering, intro headings and camera angles
keep their existing helper. The lookup bytes are cooked from the owner's
reviewed Europe v1.1 executable into ignored `data/remote-atan.bin`; no retail
table bytes are checked in. The sign, quadrant and division order are shared
logic. Table values and US executable layout: **needs NTSC confirmation**;
unknown revisions are rejected by the cooker. Default shipping cadence stays
NTSC while the current owner PAL assets remain usable. Inputs containing
`i32::MIN` retain the safe existing helper outside the verified native domain.

Source-derived NTSC literals are provisional until the NTSC retail executable
and normal journeys confirm them. Shared logic and ordering remain shared; regional literals are gathered
in `game/src/rate.rs`. PAL title timing is source-derived and still lacks an
exact retail timing measurement.

`tools/region-capture` prepares isolated PAL and NTSC entries. The retained
compact capture executable has PAL addresses compiled into it. An unknown US
revision is rejected until its layout and a layout-capable capture driver are
validated; changing a path alone is insufficient. See its README for the
required external driver interface. No original disc data is committed.

Weapon allocation preserves the native distinction between records and models.
A shield without a free model leaves protection raised. A shot meeting a mine
clears native weapon record zero and releases its retained model identity,
while the encountered mine remains unless it occupies record zero.

Using the original source this way was Manny's decision. Anyone
redistributing this code should treat those modules as derived from it, and
the rest of the rewrite-derived modules as derived from an unlicensed work.

## Written for this repository

The renderer (`game/src/render.rs`, `order.rs`, `geometry.rs`), the frame
loop and staging (`screen.rs`, `loader.rs`), the cooker's disc, LZSS, TIM,
PRM and VRAM code, the cooked formats (`shared/wo-format`), the build and
measurement tools (`host/wo-tools`) and the CD-DA mastering were written for this
project. wipeout-rewrite was read for the file layouts of `TRACK.TRV/TRF/TRS`,
`LIBRARY.TTF`, `.CMP` (LZSS) and `.PRM`, and the texture order of track
faces; no renderer code was copied.

Other references:

- [Published WipEout manual](https://www.bestoldgames.net/download/games/wipeout/wipeout-dos-manual.pdf)
  for race, HUD and weapon rules.
- Headless observation of the user's European v1.1 retail disc, for the race
  HUD layout, frontend sequence and preset-1 controls, and the ship traces
  above. DR fonts, weapon icons, the speedometer, menu images and CD-DA
  tracks are cooked or copied from that same disc.
- Headless observation of the user's WipEout 2097 (Europe) disc, run on the
  emulator and read back through its RAM as a black box (the ship record
  found by diffing RAM between runs that differ only in steering), for the
  ENHANCEMENTS option WALL COLLISION: 2097. The first 44 contacts (Talon's
  Reach, Feisar, Vector class) were all nose-first hits and gave the hard
  response; a second measurement (2026-10-19, 143 nose and 122 wing contacts
  on the same track, ship records found by RAM scan, `review/wall/` in the
  wipeout-polish lane) showed that retail 2097 answers a wing scrape with a
  kick off the wall of about 2400 and nothing else (`WING_KICK`: the speed
  along the wall is kept, no swing), and a nose hit with the rebound in
  `game/src/wall.rs` (`REBOUND`, `REBOUND_SLOPE`, `REBOUND_MIN`,
  `REBOUND_MAX`, `KEPT_NUM` / 64 of the slide kept, `SETBACK`, `SWING_BASE`).
  The rebound against the incoming speed scatters by about 10 percent and the
  swing is a rough fit that does not generalise (about 15 degrees rms
  held out). The disc is the PAL one (25 Hz updates); the constants are used
  unscaled at the port's 30 Hz. The contact test is this game's own; the
  camera was not found to react. `LIFT_MAX` is this project's own cap, so the
  1995 circuits' leaning walls cannot launch a ship. No code or data of that game is used, and no
  other WipEout 2097 source was read.
- [PSX-SPX](https://psx-spx.consoledev.net/) for the SPU's Hall reverb
  preset (the original selects it by name through the SDK).
- The PSoXide SDK and its sibling games (hk-psx for the build and hazard
  patching pattern).

Finish/results package: HUD.c1256..1262 starts Single/TT300 and Championship1 loop counters; Racectrl.c1145 decrements before the later UpdateRaceHud1699, so finish update starts at elapsed0. Local split results use the loop after both actual crossings, and participant/RACING/frozen-position verdicts adapt the disabled serial #if0 presentation at1720+. No linked transport or earned guest finish claimed by host contracts. Shared rules need NTSC confirmation.

HUD.C1268..1353 ranking now computes per-ship pairwise distances with existing GetAng/rcos/GetMagnitude helpers, both projections against the ranked ship section direction, lower-ID integer-distance ties, and the actual H2H participant mask. Previous finish positions remain frozen; result rows retain stable order if the pairwise projections yield shared ranks. NTSC confirmation remains needed.

Weapon.c contact eligibility uses signed shifted differences and the existing
32-bit GetMagnitude/SquareRoot0 quantization before ordinal selection; a
Euclidean axis bound is not equivalent. The shared ship-hit and Weapon2Mine
rules are checked against original/PAL source and focused production
contracts; **needs NTSC confirmation**. Shipping region remains NTSC.

Championship progression/completion uses PAL UpdateRaceHud80037bd0..80037d20
for final loss, bonus-dependent last circuit, Venom class/track transition
and Firestar expansion. Retail page dispatch8003cb40..8003cb70 reaches regular
and full Venom pages80039c98/80039e04, including the manual-save reminder.
Shared transitions **need NTSC confirmation**; shipping timing stays NTSC.
Original Rapier extro spline implementation and an earned chained campaign
remain unresolved; no invented replacement ending or automatic save is used.

Positional sound placement follows PAL PlayDirectionalNote8003f57c and
AdjustDirectionalNote8003f9d8: shifted world X/Z, native ratan2, inverse-camera
yaw, signed-short wrap/fold and existing attenuation/pan constants. Active
RemoteEngineSound8003fbf4 is called at8003c310 and reads camera SVECTOR velocity
(world units), despite the preserved PC source's early return. Local split
uses each actual camera; rendered-pose interpolation quantizes yaw before
negating it. Shared rules **need NTSC confirmation**. Camera physics and
whole audio fidelity remain unverified; shipping regional cadence is unchanged.

High-score entry follows PAL NewHighScore's five-callback direction delay,
empty DEL, deferred AddEntry2Table and count>=3 confirmation ownership.
Retail AddEntry2Table8005741c keeps independent pilot/position metadata;
CheckLapRecord stores lap pilot at80057790/80057838. Shared behavior
**needs NTSC confirmation**. Port save version4 appends metadata to its own
v3 format, retaining old cards/settings and explicit SAVE only; original
retail card import/ABI parity is not claimed. No pilot portrait UI is invented.

Championship finish-owned points/lives/earned flags and retained PAL
fixed-pointer standings feed the live race's Venom-before-HALL and
final-loss-after-HALL notices. Shared rules **need NTSC confirmation**.
Explicit SAVE remains unchanged; original Rapier extro spline resources
and camera/ship dispatch are unimplemented, so no full ending parity is claimed.

Rapier ending WIP: current-track Firestar/Silverstream resources and SPLINE.C dispatch are ported from retained original assets/source with PAL callback/exit corroboration. PAL spectator consumes RNG then clears JUNC_LEFT; grounded acceleration and magnet pull scale60/50; global PC AJSDELAY ending timeout is absent in PAL. Shipping remains NTSC (FR30/FR60 constants retained); these corresponding NTSC retail rules still need confirmation. Full ending rendering/camera/RNG parity and earned whole-season journey are unverified; manual SAVE only.

Active lap clocks include the crossing update, as PAL HUD80036d48..80036dd8 increments the active lap bucket by2 native frame units (one simulation step) before DrawHud reads it. Completed records/save units and finish delays stay unchanged; shared timing needs NTSC confirmation. CD TRACK preference is restored through the existing playback owner and port manual SAVE v5 appends one byte while retaining v2/v3/v4 compatibility; original PAL card ABI remains unverified.

Wall contact feedback follows PAL Wing/Nose80032e8c/800331cc: immediate contact-point directional sound, then signed-short SetVolume with (magnitude−500)<<2. Floor impact debounce remains separate. Wing cosine narrows the native SVECTOR. Confirmed for NTSC: `ntsc-exe region` aligns all 477 words of PAL 80032e8c..80033600 with US 80031dc0..80032534, and only relocated addresses differ; one-shot allocator priority/duration parity remains unresolved.

Gameplay random ownership shares the existing boot BIOS seed: PAL randy800792e4 delegates A0(2F), and supplied EU5502/US1001 firmware BFC02200 returns(x>>16)&7fff after1103515245*x+12345. Logic/grid/effect/camera consumers share this owner; host replay uses the same arithmetic locally. Native grid rejection draws retain used/zero rejects. Original render's four draw cadence, bootseed timing and other unported choice scheduling remain unresolved; no whole-frame RNG parity or unsupported-word carry credit. Shared game schedule needs NTSC retail confirmation.

Native SPU owner WIP: PAL PlayNote8003f2fc shares channels1..23 across finite notes and indefinitely reserved loops, with signed priority and latest program identity; UpdateNotes8003ec80 has distinct entry/steady/resume ownership. Sound call durations live in rate.rs with NTSC30Hz/PAL25Hz cadence retained; corresponding NTSC retail constants/scheduling need confirmation. Local two-human extra identities are an explicit adaptation. No full SPU/waveform or voice-trigger parity claim.

Digital joypad presets: PAL SetNormPadPresets80054540 confirms eight A..H action maps, separate from neGcon; MenuPlayPad80053c18 confirms staged eight-way wrapping and a32-callback delay. Shipping Modern remains the default. Native digital maps/selection are shared rules needing corresponding NTSC confirmation; no neGcon transport/twist or arbitrary remapping claim. Existing port save offsets/version remain intact, with controls1 still presetA and explicit SAVE only.

Rescue angle ownership: UpdateDroidCircle, UpdateRescueDroid and CAMERA.C UpdateCameraDroidView use native integer ratan2. The port's hover turn, ship tow heading and rescue camera now share the existing owner-disc ratio lookup instead of CORDIC angles. Correct approach/latch/tow/release state and regional cadence remain intact; corresponding NTSC helper/caller confirmation and a live fall/rescue journey remain separate requirements. Host airborne/hover boundary fixtures are not earned gameplay.

Camera ownership uses PAL external80020958..80020c98 signed-short spring/world position, native GetTargetPos/GetMagnitude, and start80020ff8 ratan2/80020fb4 sar. Start/cockpit/attract poses use native integer angle and fin rounding; interpolation, chase-distance/look-back and local two-human ownership remain explicit port adaptations. Shared rules and FR60 cadence need NTSC retail confirmation. Camera is outside the Ship callback scorer; no camera parity credit from it.
Camera chase lift retains the boot lifetime of original static vel (PAL gp+84; InitCamera does not clear it). Local two-human views have separate carry owners; this is the split adaptation, not original link transport.

Manual card workflow uses PAL MAIN active slot/name/overwrite/error menu owners
(8004ffdc, 80050be0, 800513c0..80051a34, 80051bac..80051c10,
80052a24..80052a88). Six letters plus DEL/END and two-column selection
corroborate WIPESRC menus; PC fopen and commented entry bodies are not the
applicability basis. Shared UI rules still need NTSC confirmation. Port WOPS
v2..v5 compatibility and namespaced files do not establish original retail
card ABI interoperability. Formatting/deletion remain outside this workflow.
File-name held Left/Right repeat uses the PAL five-count owner: Right is
processed before Left, and the count is decremented on the setting frame and
on released frames (80051724..80051820). This shared count still needs NTSC
retail confirmation; shipping remains NTSC and no wall-time rescaling is used.

Exhaust cone ownership follows PAL UpdateCone8005b038..8005b1e4 and caller
8003c1f4: camera then cone then weapons. Each valid tip consumes Z/X/Y BIOS
draws, with signed thrust>>4, unsigned speed>>8 and shifts9/11/11. Shared
logic needs NTSC confirmation; shipping cadence remains30Hz NTSC/25Hz PAL.
Local split applies own-ship thrust to both humans. Interpolated rendering
reads cached tips, without BIOS draws; boot seed timing and unrelated retail
particle draw cadence remain unresolved. Ship callback score excludes this
outer owner and renderer; no score credit is inferred.

Native result portraits: PAL retail 8003b158..8003b20c selects the eight pilot
CMP pairs; 80039778 loads both entries and 8003c65c..8003c66c submits the
128x140 portrait at (180,50). Original 8bpp pixels and 256-colour palettes
are retained. Shared outcome/presentation rules need NTSC confirmation;
shipping timing remains NTSC. Local split-screen results display each human
sequentially and reuse one reserved portrait column between GPU-idle frames.

Demo lifecycle: PAL retail750-callback lifetime and any new digital-button edge are confirmed; shipping NTSC retains30 seconds/900 callbacks, with its retail literal needing NTSC confirmation. Existing credits timing/roster is unchanged; only interruption shares the native callback owner.

Native demonstration selection: PAL SCES_000.10 (SHA256 1cfc2fcc1a87e71d1a506a7dc55975538ebfef44e1850f577da780398d93ae50) title80019898 and menu-idle800528dc each call randy800792e4 and reduce by8. Main800195cc/195dc establishes r19=1/r22=2; demo80019b4c reduces a separate draw by3, cases80019bb8/19bc8/19bd8 store physical tracks2/1/4 (Altima/Terramax/Karbonis). PAL-only lookup is selected in rate.rs; shipping NTSC preserves its six-circuit set pending the US disc. Shared pilot/circuit ownership uses independent BIOS draws, with NTSC native draw-order confirmation still pending. RaceCtrl calls initShipData80022430 at8003b244, then credits randy%5 at8003b3d4: credits selection now follows live Race/grid construction rather than consuming a pre-grid menu draw. Boot seed timing, intervening original scene/render draws and complete whole-frame scheduling remain unresolved; no callback scorer parity credit is claimed. Existing title/menu waits and completed-callback demo interruption are unchanged.

Local two-player lap records follow the reachable PAL CheckLapRecord
80057724..800577cc branch for race modes 4 and 5: both completed laps use
one ordinary race-mode table, a strictly faster lap replaces it, and a tie
retains its owner. Split-screen adapts the linked own/serial flag to a
per-seat owner, processes seat one before seat two after the completed
callback, and stores the actual improving pilot rather than a machine-local
ConfigData shipNum. Both live HUDs and sequential result pages show that
shared record; no race-time leaderboard entry or serial transport is implied.
Existing canonical record units and explicit manual SAVE remain unchanged.
These PAL-derived shared semantics **need NTSC confirmation**; shipping
NTSC cadence is unchanged.

### AI weapon reservation and dispatch ownership

PSX `Control.c` selects the remote hand and calls `FireWeapon` at the decision,
before the remaining timer, speed and physics work. The Race owner now supplies
that reservation sink to each ordinal callback. `WEAPON.C` retains the hand when
all 20 records are busy or fewer than five mine records can be reserved; partial
mines already reserved remain present. Successful non-Turbo reservations set the
native `haveFired` notice. Turbo needs a free record but neither occupies it nor
changes the previous notice. Single-player retains the notice; local split clears
notices before its local callbacks as an explicit multiplayer adaptation. Serial
transport is not implemented by this package. Existing human input semantics and
regional velocity scaling are preserved. These shared ownership rules require
NTSC retail confirmation.

The retained PAL corpus captures the weapon pool, but this window contains no
remote held weapon or accepted-fire transition. Its Ship-only scorer uses
`Ship::drive` with a no-op reservation sink. Its accepted-fire halfword remains
unsupported; queued `fire_request` is never scored as accepted `haveFired`. Race
reservation/ordinal side effects are covered separately by production owner tests,
not by the callback score denominator.


Weapon-grid owner WIP (2026-10-14): original PAL SCES_000.10
CycleWeaponGrids 8002dc0c..8002dfcc binds grid-major/ordinal-minor
collection, special exclusion, cooldown -30 then post-color increment,
RGB 128 for unavailable/special-disabled pads, and a signed-short phase
advance of 32 after coloring. Source Weapon.c contains PC color branches;
the retail body instead uses rsin/rcos >>5 +128, clamped to255.
DAlloc 8001dae8..8001dd44 returns allocated payload without zeroing it;
SetTrackAttributes does not explicitly initialize cycleCount. Initial PAL
phase therefore remains unresolved, including heap reuse between races.
The unbuilt phase-zero WIP is not a claim of native initialization and must
be bound to the actual first original callback before qualification.
Shipping NTSC keeps the prior render expression (race_time*8344 plus
pickup_index*166886), including white unavailable pads. Those numbers are
render coefficients, not a callback increment. Original NTSC presentation
and initial phase remain evidence dependencies; no full regional parity
or callback scorer credit is claimed. Local split uses shared grid
competition and primary-seat special presentation as an explicit adaptation.

Grid construction follows PAL race init 8003af10..8003afd4, including
repeated records when junction traversal visits the same physical face.
Packed face IDs remain immutable renderer keys, not native record IDs.
SetTrackAttributes 80030c54..80030d90 sets left/right startup colors to
(255,35,117)/(84,238,117) outside TimeTrial; it does not initialize the
phase halfword. TimeTrial skips CycleWeaponGrids and keeps authored face
colors. The completed grid callback now follows effects, so its selector
draw cannot precede effect RNG or satisfy an earlier human fire trigger.

PAL phase startup investigation is parked: retained original v1.state has
14 independently bound grid records with differing current phases; this is
not initial/first-callback evidence and none of those values is imported.
Next: capture the first native grid callback together with allocator/load
history. Grid fidelity remains partial. Shared special-disabled visibility
uses the existing NTSC unavailable-color policy (white); its render-rate
and phase coefficients remain unchanged. The PAL test region uses confirmed
grey128. Collection availability remains separate, so rivals can collect
while the primary human's SPECIAL effect disables pad presentation.

### Rocket impact note ownership

PAL retail own-ship rocket impact calls PlayNote(EXPLOSION_1, 0, 40)
at 8002a0d0..dc, then SetVolume(program 5, 0x3fff, 0x3fff) at
8002a0e0..ec. SetVolume 8003f8a0 onwards scales those arguments by the
signed sampleLevel/0x3fff before updating the program's prior channel.
Successful allocation therefore retains the ordinary sample-level amplitude;
the correction is the prior-channel overwrite when note allocation fails.
Missile and rival impacts remain directional. Shared owner behavior still
needs NTSC retail confirmation; existing shipping volume/cadence constants
and the port's effects-level option policy are preserved.

Native title decision ownership: PAL SCES_000.10 MAIN80019870–80019884 computes25×30 or25×5 title loops and expires before polling START at80019928–80019934. START is admitted from loop11. Swap8001a474 includes the ATTRACT extra VSync wait, consistent with the retained1500/250-VBlank PAL intervals. Shared title ownership now gives expiry priority over a simultaneous fresh START. The PAL test-region gate suppresses the first10 rendered title loops; shipping NTSC retains1860/300-VBlank waits and immediate START eligibility, both needing NTSC retail confirmation. Existing menu-idle policy is retained: PAL MenuControl80048e3c discards its incoming timeout, but external deadline ownership has not been fully excluded, so the PC-derived180-second menu interval remains unqualified. This title package claims no menu-idle timing or Ship callback parity improvement.

Thrust VECTOR ownership: PAL shipTrkReaction stores and consumes words29–31; remote race callbacks preserve their prior semantic state. The native writer/callee ordering and initialization lifetime need NTSC confirmation. Shipping NTSC timing/constants remain unchanged; safe fresh Rust zero storage is not a claim about original heap contents.

Audio configuration: PAL MusicVSfx8004f0a4 reads held slider inputs, left before right, clamps0..218, previews SHIELDS through the latest channel, and uses150×position for CD volume. Entry8004a854 reserves program15 indefinitely and stages committed settings; confirm8004a39c commits them and kills the preview, Back8004c258 only kills it (no invented CD rollback). Release on the slider row mutes without freeing the reservation; the CD row does not write that preview channel. Native gain/input/caller semantics and corresponding NTSC literals/cadence need NTSC confirmation. Shipping NTSC remains default; legacy/default independent levels stay unchanged until slider adjustment, and port-savev6 appends the precise balance without moving older fields. No original-card ABI or automatic save claim.

Native race-pause modal START/Cross ownership, UP/LEFT priority and NO edge consumption follow the PAL executable; corresponding NTSC retail confirmation remains pending. Shipping NTSC timing constants and local menu extensions are retained. Native CD pause/resume remains unsupported by the pinned XA Player API and is not claimed by this input-owner package.


Race music suspension source integration follows PAL retail Pause at 0x8003bba0,
Continue Play at 0x8003bf38, and AYRACE CDRestart ownership: a new CD TRACK audition
cancels the previous pause; Back does not restore the previous song. These pause
and continuation semantics need NTSC confirmation. The default shipping XA path
adapts this CDDA ownership through the proposed owned Player suspend/resume API;
no sample-exact cursor parity is claimed. Holding a pending loader restart while
an extension Options page remains paused is a port extension, separate from the
native race owner. Opt-in CDDA integration is parked. The full SDK candidate 84a220abc5f1952c2f87453f82ff55a4508052a2 was
materialized from its exact local committed tree for pre-publication qualification.
The shipping-shaped XA consumer passed fresh layout, hazard and stack guards;
ordinary guest state confirmed acknowledged hold through NO, Continue release
without a queued restart, and race-exit cleanup. Cached head position had not
refreshed, so no audible, head-advance or sample-exact continuation is claimed.
Real-hardware XA suspension remains unverified. SDK publication precedes game
landing; the local candidate build did not change the installed game.


Mine light ownership follows WIPESRC PSX Weapon.c UpdateMine: after the positive
count decrement, the first eight GT3 corners use r=(rsin(count*140)>>6)+230 capped
at255, with corner0 red230 and the other corners green64. The model keeps its
last color across reuse, zero-count expiry and native Restart/Retry; only the
new race/track initWeapons PRM reload clears it. The port owns these colors
outside its reconstructed Race. Draw calls and compacted record indices do not
advance it. Actual cooked mine primitives match the GT3 mapping.
PAL compiled color stores and NTSC presentation still need confirmation. Existing
shipping NTSC weapon duration, simulation cadence, RNG and selection are unchanged.
