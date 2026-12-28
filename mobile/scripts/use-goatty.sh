#!/bin/sh
# Builds the core against a goatty checkout instead of the pinned revision:
#
#   scripts/use-goatty.sh ../goatty    from now on
#   scripts/use-goatty.sh              back to the pinned one
#
# Writes core/.cargo/config.toml, which Git ignores.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
config=$root/core/.cargo/config.toml
if [ $# -eq 0 ]; then
  rm -f "$config"
  exit
fi
goatty=$(cd "$1" && pwd)
mkdir -p "$root/core/.cargo"
{
  echo '[patch."https://github.com/goatty-dev/goatty"]'
  for crate in client config net proto term; do
    echo "goatty-$crate = { path = \"$goatty/crates/goatty-$crate\" }"
  done
} > "$config"
