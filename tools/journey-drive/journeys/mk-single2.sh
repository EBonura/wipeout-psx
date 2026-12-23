#!/bin/bash
# mk-single2.sh CLASS(0|1) CIRCUIT(0..6) NAME : single race after a cold boot and manual LOAD of the earned save
class=$1; circuit=$2; name=$3
cat <<S
# Single race on the earned save: class $class circuit $circuit, ordinary pad input only.
expect wipeout_psx::progress::PROGRESS 0 2 0
at 80
press cross
at 779
press start
at 879
press down
wait 40
press down
wait 40
press cross
wait 120
press cross
wait 120
press cross
wait 250
expect wipeout_psx::progress::PROGRESS 0 1 1
${3:+shot ${name}-loaded}
press triangle
wait 100
press cross
wait 80
S
if [ "$class" = 1 ]; then echo "press down"; echo "wait 40"; fi
cat <<S
shot ${name}-class
press cross
wait 80
press down
wait 40
press cross
wait 80
press cross
wait 80
press cross
wait 80
S
for ((k=0;k<circuit;k++)); do echo "press down"; echo "wait 30"; done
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
S
