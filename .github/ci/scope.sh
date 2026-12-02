#!/bin/sh
# What a branch's changes since it left main can break, for CI to skip what they
# cannot. Never used on main, where everything runs. Prints one word:
#   docs  every change is prose: only the JS checks run
#   js    every change is page or test code Rust never reads: the Rust-only jobs skip
#   full  anything else, including any file this script does not know
# The lists name what is safe, so a new kind of file runs everything. Rust reads
# some files outside src-tauri (package.json's version, bindings.ts,
# recording-defaults.json, parity's fixture and goldens), which is why neither
# tauri/src as a whole nor parity is on the js list.
#
# Usage: scope.sh <base commit> <head commit>
set -eu

base=$(git merge-base "$1" "$2")
files=$(git diff --name-only "$base" "$2")
echo "changes since $base:" >&2
echo "$files" >&2

docs='^(docs/.*|.*\.md|LICENSE)$'
js='^(tauri/src/.*\.(ts|tsx|css)|tauri/test/.*|tauri/lint/.*|tauri/bunfig\.toml|parity/test/.*|parity/bunfig\.toml)$'
rust_reads='^(tauri/src/bindings\.ts)$'

if [ -z "$files" ]; then
  echo full
elif ! echo "$files" | grep -v -E "$docs" | grep -q .; then
  echo docs
elif ! echo "$files" | grep -v -E "$docs" | grep -v -E "$js" | grep -q . &&
  ! echo "$files" | grep -q -E "$rust_reads"; then
  echo js
else
  echo full
fi
