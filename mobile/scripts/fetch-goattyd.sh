#!/bin/sh
# Downloads goattyd for this computer from the goatty release the app installs,
# checked against the checksum in the app:
#
#   scripts/fetch-goattyd.sh FILE
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
install=$root/core/crates/goatty-mobile-core/src/install.rs
version=$(sed -n 's/^.*const VERSION: &str = "\(.*\)";.*$/\1/p' "$install")
target=$(uname -m)-linux
name=goattyd-$target
sum=$(grep "target: \"$target\"" "$install" | grep -oE '[0-9a-f]{64}')
[ -n "$version" ] && [ -n "$sum" ] || { echo "no goattyd for $(uname -m) in install.rs" >&2; exit 1; }
curl -fsSL -o "$1" "https://github.com/goatty-dev/goatty/releases/download/v$version/$name"
echo "$sum  $1" | sha256sum -c -
