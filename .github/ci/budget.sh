#!/bin/sh
# Fails a job that ran past its budget, counted from the start of the setup action.
# A job whose Rust lane restored on its exact key gets the warm budget; one that
# rebuilt dependencies, after a lockfile, toolchain or ci.yml change, the cold one.
# Budgets sit in ci.yml and AGENTS.md: measured times plus a margin for runners,
# which on macOS ran the same work up to twice as fast as each other. A job that
# outgrows its budget has slowed down: find out why before raising it.
#
# Usage: budget.sh <warm seconds> <cold seconds> <lane hit: "true", or "" on a miss>
set -eu
budget=$2
regime=cold
if [ "$3" = true ]; then
  budget=$1
  regime=warm
fi
elapsed=$(($(date +%s) - JOB_START))
echo "$elapsed s of a $budget s $regime budget"
if [ "$elapsed" -gt "$budget" ]; then
  echo "::error::over budget: $elapsed s against $budget s ($regime)"
  exit 1
fi
