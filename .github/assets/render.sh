#!/usr/bin/env sh
# Renders the README banner and the GitHub social preview from src/brand.html,
# and the README's goattyd diagram from src/goattyd.html.
# Needs Google Chrome or Chromium and network access (Google Fonts).
#   .github/assets/render.sh
# Upload social-preview.png in the repository's Settings → General → Social preview.
set -eu
cd "$(dirname "$0")"
chrome=$(command -v google-chrome-stable || command -v google-chrome || command -v chromium || command -v chromium-browser)

shot() { # name page width height scale
  "$chrome" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor="$5" \
    --default-background-color=00000000 --virtual-time-budget=8000 \
    --window-size="$3,$4" --screenshot="$PWD/$1" "file://$PWD/src/$2" 2>/dev/null
}

shot banner.png "brand.html#banner" 1280 400 2
shot social-preview.png "brand.html#social" 1280 640 1
shot goattyd.png goattyd.html 1280 560 2
