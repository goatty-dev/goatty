#!/bin/sh
# Everything the Xcode project needs, and the project itself. Run it again
# after a change to the core, the icons or ios/project.yml. Needs a Mac with
# Xcode, Rust and XcodeGen (brew install xcodegen).
#
#   scripts/ios-setup.sh [phone|release]
set -eu
cd "$(dirname "$0")/.."
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
scripts/ios-framework.sh "${1:-phone}"
scripts/ios-assets.py
xcodegen --quiet --spec ios/project.yml
echo "Open ios/Goatty.xcodeproj"
