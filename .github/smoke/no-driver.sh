#!/bin/sh
# What only a debug or parity build may hold, searched for in a release binary. The
# parity driver logs bmt-parity-driver and nothing else compiles it in; command names
# would prove nothing, being common words that strip removes anyway. BMT_DATA_ROOT
# too: a release build must not be redirectable away from the player's real data
# folder (paths.rs), and it has no guard. devDependencies: only package.json's
# version is embedded, not the file (build.rs).
#
# Usage: no-driver.sh <release binary>
set -eu

ls -l "$1"
for marker in bmt-parity-driver BMT_PARITY_TOKEN BMT_DATA_ROOT \
  'Debug and parity builds never' devDependencies BMT_PARITY_CA BMT_PARITY_LEAGUE_DIR \
  BMT_PARITY_GITHUB BMT_PARITY_PACKAGED BMT_PARITY_VERSION; do
  if grep -a -q -F "$marker" "$1"; then
    echo "release binary contains $marker"
    exit 1
  fi
  echo "release binary: no $marker"
done
