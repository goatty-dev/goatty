#!/bin/sh
# Builds the core as GoattyMobile.xcframework for iPhones and the simulator,
# with its Swift bindings next to it. Needs a Mac with Xcode.
#
#   scripts/ios-framework.sh [phone|release]
#
# `phone` builds much faster and is nearly as fast to use.
set -eu
cd "$(dirname "$0")/../core"
profile=${1:-release}
out=../ios/build
mkdir -p "$out"
rm -rf "$out/headers" "$out/swift" "$out/GoattyMobile.xcframework"
mkdir -p "$out/headers"
# The same as in ios/project.yml, or the linker warns about every object.
export IPHONEOS_DEPLOYMENT_TARGET=17.0
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  cargo build --locked --profile "$profile" -p goatty-mobile-ffi --target "$target"
done
library=target/aarch64-apple-ios/$profile/libgoatty_mobile.a
cargo build --locked --profile phone -p uniffi-bindgen
target/phone/uniffi-bindgen generate --library "$library" --language swift --out-dir "$out/swift"
mv "$out"/swift/*.h "$out/headers/"
cp crates/goatty-mobile-ffi/include/goatty_frames.h "$out/headers/"
{
  cat "$out"/swift/*.modulemap
  printf 'module GoattyFrames {\n    header "goatty_frames.h"\n    export *\n}\n'
} > "$out/headers/module.modulemap"
rm "$out"/swift/*.modulemap
xcodebuild -create-xcframework \
  -library "$library" -headers "$out/headers" \
  -library "target/aarch64-apple-ios-sim/$profile/libgoatty_mobile.a" -headers "$out/headers" \
  -output "$out/GoattyMobile.xcframework"
