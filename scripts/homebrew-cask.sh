#!/usr/bin/env bash
# Write the Homebrew cask (packaging/homebrew/goatty.rb) for a release's
# universal macOS .zip to OUT_FILE: its version and checksum filled in.
# Usage: scripts/homebrew-cask.sh OUT_FILE goatty-<version>-universal-macos.zip
set -euo pipefail

[ $# -eq 2 ] || { echo "usage: $0 OUT_FILE goatty-<version>-universal-macos.zip" >&2; exit 2; }
out=$1 archive=$2
root=$(cd "$(dirname -- "$0")/.." && pwd)

file=$(basename -- "$archive")
version=${file#goatty-}
version=${version%-universal-macos.zip}
[ "$version" != "$file" ] || { echo "not a goatty universal macOS archive: $file" >&2; exit 1; }
if command -v sha256sum >/dev/null; then
    sum=$(sha256sum -- "$archive" | cut -d' ' -f1)
else
    sum=$(shasum -a 256 -- "$archive" | cut -d' ' -f1)
fi

mkdir -p "$(dirname -- "$out")"
sed -e "s/^  version \".*\"\$/  version \"$version\"/" \
    -e "s/^  sha256 \".*\"\$/  sha256 \"$sum\"/" \
    "$root/packaging/homebrew/goatty.rb" >"$out"
grep -q "^  version \"$version\"\$" "$out" && grep -q "^  sha256 \"$sum\"\$" "$out" ||
    { echo "failed to fill in $out" >&2; exit 1; }
