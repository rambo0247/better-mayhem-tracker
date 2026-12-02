#!/bin/sh
# Starts a build with no BMT_DATA_ROOT, so it resolves to this machine's real data
# folder, and checks the data guard stops it: exit 78 and the guard's message. Run
# it on CI runners only, whose real folder is their own. A build that has lost its
# guard starts the app instead, which this kills after 30 s and fails.
#
# The guard's message is the only text with "Debug and parity builds never"; the
# parity driver prints "refused to start" too.
#
# Usage: refuses-real-data.sh <exe> <log file>
set -u
exe=$1
log=$2

env -u BMT_DATA_ROOT "$exe" > "$log" 2>&1 &
pid=$!
for _ in $(seq 30); do
  if ! kill -0 "$pid"; then break; fi
  sleep 1
done
if kill -0 "$pid"; then
  kill "$pid"
  cat "$log"
  echo "FAIL: still running after 30 s, so the guard let it start"
  exit 1
fi
code=0
wait "$pid" || code=$?
cat "$log"
if [ "$code" -ne 78 ]; then
  echo "FAIL: exit $code, the guard exits 78"
  exit 1
fi
if ! grep -q -F 'Debug and parity builds never' "$log"; then
  echo "FAIL: no guard message"
  exit 1
fi
echo "refused, exit 78"
