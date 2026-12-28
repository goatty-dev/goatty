#!/bin/sh
# Turns goatty's logos of coding agents into pictures for the app. Android's
# own vector format has no filters or masks, and reads arcs differently.
#
#     scripts/agent-icons.sh ../goatty/crates/goatty-app/assets/agents
#
# Needs rsvg-convert and cwebp.
set -eu
out="$(dirname "$0")/../android/app/src/main/res/drawable-nodpi"
mkdir -p "$out"
for svg in "$1"/*.svg; do
    name=$(basename "$svg" .svg | tr - _)
    # Those without a color of their own are tinted in the app, for which white is the start.
    sed 's/currentColor/#fff/' "$svg" | rsvg-convert -w 96 -h 96 -o "/tmp/agent-$$.png"
    cwebp -quiet -lossless "/tmp/agent-$$.png" -o "$out/agent_$name.webp"
done
rm -f "/tmp/agent-$$.png"
