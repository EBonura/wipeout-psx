#!/usr/bin/env bash
# US disc, default settings, no input card. Run from the repository root.
set -eu
out=${1:?provide a new output directory}
disc=${2:-build/wipeout-psx}
driver=tools/journey-drive/target/release/journey-drive
compare=tools/journey-drive/compare-laps.sh
if [[ $# -le 2 ]]; then
    if [[ -n ${LAP_BASELINE:-} ]]; then
        bash "$compare" "$LAP_BASELINE" "$LAP_BASELINE" >/dev/null
        export LAP_MATRIX_WORKER=1
    fi
    mkdir "$out"
    shasum -a 256 "$disc.bin" "$disc.map" >"$out/hashes"
    for class in venom rapier; do
        for circuit in {0..6}; do
            for view in cockpit chase; do echo "$class $circuit $view"; done
        done
    done | xargs -P "${JOBS:-2}" -n 3 bash "$0" "$out" "$disc"
    if [[ -e "$out/regression" ]]; then
        echo "Stopped after a slower lap. No complete summary." >&2
        exit 1
    fi
    echo 'class,circuit,view,ticks,misses,longest_repeat,fps' >"$out/summary.csv"
    cat "$out"/*.row >>"$out/summary.csv"
    if [[ -n ${LAP_BASELINE:-} ]]; then
        bash "$compare" "$LAP_BASELINE" "$out"
    fi
    exit
fi
class=$3
if [[ -n ${LAP_BASELINE:-} && -e "$out/regression" ]]; then exit 0; fi
i=$4
view=$5
id=$class-$i-$view
cam=0
if [[ $view = chase ]]; then cam=200; fi
{
cat <<END
at 235
press cross
at 934
press start
at 1034
press l1+r1+select+cross
END
if [[ $class = rapier ]]; then printf "at 1094\npress down\n"; fi
cat <<END
at 1114
press cross
at 1174
press down
at 1194
press cross
at 1274
press cross
at 1354
press cross
at 1434
END
for ((j=0;j<i;j++)); do echo 'press down';echo 'wait 16';done
cat <<END
wait 76
shot circuit
press cross
wait 940
shot ready
press cross
race lap 10000 laps=1 chase=$cam shots=3500
END
} >"$out/$id.script"
"$driver" --cue "$disc.cue" --map "$disc.map" --script "$out/$id.script" --out "$out/$id" >"$out/$id.log" 2>&1
grep -q 'race lap: finished=true' "$out/$id.log" || { echo "$id incomplete" >&2; exit 1; }
awk -F, -v route="$class,$i,$view" '
    NR > 1 {
        if (n && $1 != previous + 1) gap = 1
        previous = $1
        n++
        if (!$4) { missed++; run++; if (run > longest) longest = run }
        else run = 0
    }
    END {
        if (!n || gap) exit 1
        printf "%s,%d,%d,%d,%.3f\n", route,n,missed,longest,33868800/571237*(n-missed)/n
    }
' "$out/$id/lap-cadence.csv" >"$out/$id.row"
if [[ -n ${LAP_BASELINE:-} ]]; then
    bash "$compare" "$LAP_BASELINE" "$out/$id.row" --row || {
        status=$?
        [[ $status == 1 ]] || exit "$status"
        [[ ${LAP_MATRIX_WORKER:-} == 1 ]] || exit 1
        touch "$out/regression"
    }
fi
