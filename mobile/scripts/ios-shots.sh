#!/usr/bin/env bash
# Runs the iPhone app's tests in a simulator and takes a picture of every
# screen they get to: scripts/ios-shots.sh "iPhone 17" out/phone
# Build first with `xcodebuild build-for-testing -derivedDataPath ios/build/derived`.
set -euo pipefail
cd "$(dirname "$0")/.."
name=$1
out=$2
shift 2
mkdir -p "$out"
out=$(cd "$out" && pwd)
id=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
print(next(d["udid"] for r, ds in reversed(json.load(sys.stdin)["devices"].items()) if "iOS" in r for d in ds if d["name"] == sys.argv[1]))' "$name")
# One at a time: a small Mac has no memory for two.
xcrun simctl shutdown all || true
xcrun simctl boot "$id"
xcrun simctl bootstatus "$id" -b > /dev/null
xcrun simctl status_bar "$id" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3 || true
# As on a new phone.
xcrun simctl uninstall "$id" dev.goatty.mobile 2> /dev/null || true
# The test asks for a picture with a file, and goes on once that's gone.
(
    while true; do
        for want in "$out"/*.want; do
            [ -e "$want" ] || continue
            xcrun simctl io "$id" screenshot "${want%.want}.png" > /dev/null 2>&1 || true
            rm -f "$want"
        done
        sleep 0.05
    done
) &
shots=$!
# Why the app ended, if it crashed: next to the pictures.
began=$(mktemp)
finish() {
    kill "$shots" 2> /dev/null || true
    find ~/Library/Logs/DiagnosticReports -name "*.ips" -newer "$began" -exec cp {} "$out/" \; 2> /dev/null || true
}
trap finish EXIT
# A test that hangs must not hang everything.
TEST_RUNNER_SHOTS=$out perl -e 'alarm shift; exec @ARGV' "${LIMIT:-1500}" xcodebuild test-without-building -project ios/Goatty.xcodeproj -scheme Goatty \
    -destination "id=$id" -derivedDataPath ios/build/derived "$@"
