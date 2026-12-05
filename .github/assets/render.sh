#!/usr/bin/env sh
# Renders the README banner and the GitHub social preview from src/brand.html.
# Needs Google Chrome or Chromium and network access (Google Fonts).
#   .github/assets/render.sh
# Upload social-preview.png in the repository's Settings → General → Social preview.
set -eu
cd "$(dirname "$0")"
chrome=$(command -v google-chrome-stable || command -v google-chrome || command -v chromium || command -v chromium-browser)
page="file://$PWD/src/brand.html"

shot() { # name hash width height scale
  "$chrome" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor="$5" \
    --default-background-color=00000000 --virtual-time-budget=8000 \
    --window-size="$3,$4" --screenshot="$PWD/$1" "$page#$2" 2>/dev/null
}

shot banner.png banner 1280 400 2
shot social-preview.png social 1280 640 1
