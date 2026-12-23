#!/bin/sh
# Fail when guest source names a 64/128-bit integer or a float type. The scan is the SDK's
# (psoxide-dev no64-scan, in the SDK `cargo wo build` hydrates into .psoxide); mark a reviewed
# exception with `// psx-numeric-allow-next-line: reason`. Wide arithmetic is psx_math::Wide.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
[ -d "$root/.psoxide" ] || { echo "no .psoxide: run 'cargo wo build' once to hydrate the SDK" >&2; exit 2; }
cd "$root/.psoxide"
exec cargo run --release --quiet -p psoxide-dev -- no64-scan "$root/game/src"
