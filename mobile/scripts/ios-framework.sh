#!/bin/sh
# Builds the core as GoattyCore.xcframework for iPhones and the simulator,
# with its Swift bindings next to it. Needs a Mac with Xcode.
set -eu
cd "$(dirname "$0")/../core"
out=../ios/build
rm -rf "$out"
mkdir -p "$out/headers"
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  cargo build --locked --release -p goatty-mobile-ffi --target "$target"
done
cargo build --locked -p goatty-mobile-ffi -p uniffi-bindgen
target/debug/uniffi-bindgen generate --library target/debug/libgoatty_mobile.dylib --language swift --out-dir "$out/swift"
mv "$out"/swift/*.h "$out/headers/"
cat "$out"/swift/*.modulemap > "$out/headers/module.modulemap"
rm "$out"/swift/*.modulemap
xcodebuild -create-xcframework \
  -library target/aarch64-apple-ios/release/libgoatty_mobile.a -headers "$out/headers" \
  -library target/aarch64-apple-ios-sim/release/libgoatty_mobile.a -headers "$out/headers" \
  -output "$out/GoattyCore.xcframework"
