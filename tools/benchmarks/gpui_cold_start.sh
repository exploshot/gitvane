#!/usr/bin/env bash
set -u
BIN=$1
FIXTURE=$2
RUNS=${3:-12}
OUT=${4:?csv output path required}
TIMEOUT_S=60
EVENT=first_dashboard_frame_with_rows
echo "run,elapsed_ms,wall_ms" > "$OUT"
for run in $(seq 1 "$RUNS"); do
  rm -f "$FIXTURE/gitvane.log" "$FIXTURE/gitvane.log.1"
  start=$(python3 -c 'import time;print(time.monotonic_ns())')
  GITVANE_DATA_DIR="$FIXTURE" "$BIN" > "$FIXTURE/stdout-$run.log" 2>&1 &
  pid=$!
  ms=""
  wall=""
  deadline=$((SECONDS + TIMEOUT_S))
  while [ $SECONDS -lt $deadline ]; do
    if grep -q "$EVENT" "$FIXTURE/gitvane.log" 2>/dev/null; then
      now=$(python3 -c 'import time;print(time.monotonic_ns())')
      wall=$(( (now - start) / 1000000 ))
      ms=$(grep "$EVENT" "$FIXTURE/gitvane.log" | head -1 | grep -oE 'elapsed_ms[":= ]+[0-9.]+' | grep -oE '[0-9.]+$')
      break
    fi
    if ! kill -0 $pid 2>/dev/null; then break; fi
    sleep 0.02
  done
  kill $pid 2>/dev/null
  wait $pid 2>/dev/null
  echo "$run,${ms:-NA},${wall:-NA}" | tee -a "$OUT"
  sleep 2
done
