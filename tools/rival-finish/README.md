# Ordinary rival finish regression

Build the normal game first so its owner-cooked data and pinned SDK source are available. This small read-only observer imports the actual Ship type and portable SDK math modules; it does not build the SDK project or add a shipping endpoint.

After a separate numeric disk preflight of at least3145728KiB, run from the repository root with explicit retained frontend, port disc and a new private output directory:

```sh
CARGO_INCREMENTAL=0 CARGO_TARGET_DIR="$WO_FINISH_HOST_TARGET" cargo run --release --manifest-path tools/rival-finish/Cargo.toml -- run "$WO_FINISH_FRONTEND" "$WO_FINISH_PORT_CUE" "$WO_FINISH_OUTPUT" finished
```

The normal controller route chooses Venom/Altima single race, switches to chase view and waits. No unlock chord, RAM fixture or forced finish is used. Capture stops at28000 controller polls or20billion instructions, produces one frame and2MiB RAM, and rejects an existing output directory or an incomplete poll window. The accepted source-bound runs used a larger120billion instruction cap but actually completed below9billion.

The observer identifies a unique progressed fleet by the eight pilot/team identities, one human and naturally advanced rival laps. It excludes the all-lap-zero constructor copy and asserts all seven rivals completed three laps and have RACING clear. Layout offsets come from the actual Ship type, not a fixed guest address. It prints the resolved fleet and per-ship state. The before version leaves every rival RACING set; pass `racing` instead of `finished` to test that baseline. This does not claim a completed human race, championship, earned unlock or whole-game parity.

Existing dumps can be checked cheaply with `cargo run --release --manifest-path tools/rival-finish/Cargo.toml -- RAM_PATH finished`. The committed observer was built and checked on both accepted before/after normal captures. The capture launcher reuses their exact controller schedule; its new wrapper itself has not been replayed separately. No generic emulator or test framework changes are needed.
