#!/bin/sh
# The identity the 1.2.1 updater and the data folder depend on: the bundle id, the
# executable's name, the version, and a signature that holds. Given a requirement
# file, also the signature's designated requirement, which macOS checks each update
# against the old build's to keep the user's privacy grants.
#
# Usage: check-mac-bundle.sh <.app> <version> [designated requirement file]
set -eu

app="$1"
plist="$app/Contents/Info.plist"
codesign --verify --deep --strict "$app"
test "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$plist")" = com.better-mayhem-tracker.app
test "$(/usr/libexec/PlistBuddy -c 'Print CFBundleExecutable' "$plist")" = "Better Mayhem Tracker"
test "$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$plist")" = "$2"
test -f "$app/Contents/MacOS/Better Mayhem Tracker"
if [ $# -ge 3 ]; then
  # An ad hoc signature prints its requirement as a comment, so it never matches
  actual=$(codesign -d -r- "$app" 2>&1 | sed -n 's/^designated => //p')
  expected=$(cat "$3")
  if [ "$actual" != "$expected" ]; then
    echo "designated requirement: $actual"
    echo "expected:               $expected"
    exit 1
  fi
fi
echo "bundle identity: ok"
