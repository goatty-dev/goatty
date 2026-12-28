#!/bin/sh
# Builds the iPhone app without a signature, as ios/build/goatty.ipa. AltStore
# and Sideloadly sign it with anyone's Apple ID and put it on their phone: see
# docs/ios-testing.md. Run scripts/ios-setup.sh release first. Needs a Mac.
set -eu
cd "$(dirname "$0")/.."
out=ios/build/ipa
rm -rf "$out" ios/build/goatty.ipa
xcodebuild build -project ios/Goatty.xcodeproj -scheme Goatty -configuration Release \
  -destination 'generic/platform=iOS' -derivedDataPath ios/build/derived-release \
  CODE_SIGNING_ALLOWED=NO COMPILER_INDEX_STORE_ENABLE=NO
mkdir -p "$out/Payload"
cp -R ios/build/derived-release/Build/Products/Release-iphoneos/goatty.app "$out/Payload/"
(cd "$out" && zip -qry ../goatty.ipa Payload)
ls -lh ios/build/goatty.ipa
