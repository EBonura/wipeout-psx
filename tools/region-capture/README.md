# Regional capture preparation

Compile the standalone Rust wrapper with `rustc main.rs -o /private/region-capture`.
Set the four environment paths named by each entry in `regions.tsv`. All paths
must be absolute. PAL and NTSC output roots must differ. No paths or original
data are embedded in the configuration. US disc/state/press paths can be set
now; its layout stays `-` until verified.

`region-capture regions.tsv pal-eu11 /retained/callback_compact pilot-01 1045 1048 CUE_SHA`
prints the exact command without launching it. Add `--execute` to run the
retained PAL capture. Execution verifies the known Europe v1.1 cue/data hashes
and retained tool hash, rejects POKES, reserves a new directory and streams
gzip output. Existing directories, including partial failed captures, are
never reused. The retained tool independently enforces its 5 GiB disk floor.
This package does not build or change an emulator.

For a PAL-configured port build, use a private game worktree and run
`cargo wo build --comparison-pal --no-pgo --no-publish --disc OWN_PAL_CUE
--sdk-source PINNED_SDK`. Outputs and compiler target are under
`build/comparison-pal`, remembered state under `.wopsx/comparison-pal`, and
publication is disabled regardless of `--no-publish`. PAL PGO lookup uses
`wipeout-pal` profiles only, never the shipping NTSC profile. Current PAL
profiles are not supplied; `--no-pgo` makes this an explicit comparison build.
Default `cargo wo build` remains NTSC; `--features pal` alone is rejected.
Use separate worktrees for discs because cooked `data` belongs to that tree.

The NTSC entry currently rejects capture, including an attempt to give it the
PAL layout. The retained tool hardcodes addresses and cannot accept a US layout.
Preparation and dry-run coverage are ready; second-disc capture is not complete.
The retained PAL tool's old phase12/13 points at a three-pointer setter rather
than UpdateRaceHud. Callback fixtures remain usable within their prior limits,
but HUD outer phases are unsupported. No output from this wrapper certifies
complete HUD/weapon/world parity; external driver correction is required.

## External coordinator request

Provide a retained capture driver accepting `--disc CUE --state STATE
--press SCRIPT --layout LAYOUT --out FRESH_PATH --from TICK --end TICK`.
Layout must include region/revision, verified cue and executable identity,
ship stride/word schema and fleet discovery criteria, player/remote callback
entry and return rules, outer axes/HUD/weapons/contact/random entry points,
RNG/pad/xpad/opad globals, GP-relative reverse/input/thrust fields, controller
mapping base, ship-order discovery schema, weapon count/stride/word layout,
race globals and start-line tables. All current fixed addresses must be
supplied by the validated layout, never inherited from PAL for another disc.
Require unknown layouts to fail before replay, matched callbacks and complete
footer, bounded runtime/output, independent region outputs and no overwrite.
Keep the current PAL decoder schema/version and lossless gzip path compatible.

Once that retained driver and US layout are validated, register their adapter
and hashes in this wrapper, change the NTSC entry layout and set the US paths.
Then NTSC-versus-NTSC scoring can start without altering the existing PAL corpus.
