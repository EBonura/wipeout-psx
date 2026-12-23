#!/bin/bash
# mk-single.sh CLASS(0|1) CIRCUIT(0..6) NAME  -> single-race journey script on stdout
class=$1; circuit=$2; name=$3
cat <<S
# Single race: class $class circuit $circuit, ordinary pad input only.
at 80
press cross
at 779
press start
at 879
press cross
at 959
S
if [ "$class" = 1 ]; then echo "press down"; echo "at 979"; fi
cat <<S
press cross
at 1019
press down
at 1039
press cross
at 1119
press cross
at 1199
press cross
at 1279
S
t=1279
for ((k=0;k<circuit;k++)); do echo "press down"; t=$((t+20)); echo "at $t"; done
cat <<S
shot ${name}-circuit-page
press cross
race ${name} 40000
wait 150
shot ${name}-results
press cross
wait 150
shot ${name}-p1
press cross
wait 150
shot ${name}-p2
press cross
wait 150
shot ${name}-p3
press cross
wait 150
shot ${name}-p4
press cross
wait 150
shot ${name}-p5
press cross
wait 150
shot ${name}-p6
S
