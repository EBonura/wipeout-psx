#!/usr/bin/env bash
# Compare complete lap-matrix summaries without rounding the rate before testing.
set -eu
before=${1:?provide baseline and candidate matrix directories}
after=${2:?provide a candidate matrix directory}
single=0
if [[ ${3:-} == --row ]]; then
    single=1
else
    after="$after/summary.csv"
fi
awk -F, -v single="$single" '
    FNR == 1 {
        file++
        if (file == 1 || !single) {
            if ($0 != "class,circuit,view,ticks,misses,longest_repeat,fps") bad = 1
            next
        }
    }
    {
        key = $1 "," $2 "," $3
        if (NF != 7 || $1 !~ /^(venom|rapier)$/ || $2 !~ /^[0-6]$/ ||
            $3 !~ /^(chase|cockpit)$/ || $4 !~ /^[1-9][0-9]*$/ ||
            $5 !~ /^[0-9]+$/ || $5 > $4 || $6 !~ /^[0-9]+$/ || $6 > $5 ||
            seen[file,key]++) { bad = 1; next }
        count[file]++
        ticks[file] += $4
        missed[file] += $5
        if (file == 1) {
            t[key] = $4
            m[key] = $5
            longest[key] = $6
        } else if (t[key] && ($5 * t[key] > m[key] * $4 || $6 > longest[key])) {
            printf "%s: %+.5f FPS, longest repeat %d -> %d\n", key,
                (m[key] / t[key] - $5 / $4) * 33868800 / 571237, longest[key], $6
            worse++
        }
    }
    END {
        if (single) {
            if (bad || count[1] != 28 || count[2] != 1) {
                print "Expected a complete baseline and one lap row" > "/dev/stderr"
                exit 2
            }
            exit (worse > 0)
        }
        if (bad || count[1] != 28 || count[2] != 28) {
            print "Expected two complete 28-route lap matrices" > "/dev/stderr"
            exit 2
        }
        printf "Weighted FPS %.5f -> %.5f, %d/28 regressions\n",
            (1 - missed[1] / ticks[1]) * 33868800 / 571237,
            (1 - missed[2] / ticks[2]) * 33868800 / 571237, worse
        exit (worse > 0)
    }
' "$before/summary.csv" "$after"
