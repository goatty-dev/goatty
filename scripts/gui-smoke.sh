#!/bin/sh
# Start the goatty GUI and check that it draws its first window
# (`goatty --smoke-test`, crates/goatty-app/src/smoke.rs). release.yml runs it
# on the built packages, so a release whose app crashes on startup isn't
# published (docs/releasing.md).
#
#   scripts/gui-smoke.sh [GOATTY]      (default: goatty on PATH)
#
# Sandboxed: its own HOME, XDG dirs and GOATTY_SOCKET, so it never sees a
# running goattyd; it stops the goattyd it started. On Linux without a
# display it starts Xvfb, which needs Xvfb and a Vulkan driver (mesa's
# lavapipe: mesa-vulkan-drivers, or vulkan-swrast on Arch).
set -eu

goatty=$(command -v "${1:-goatty}") || { echo "gui-smoke: no ${1:-goatty}" >&2; exit 1; }
# goatty starts the goattyd beside it.
goattyd="$(dirname "$goatty")/goattyd"

sandbox=$(mktemp -d)
mkdir -p "$sandbox/home" "$sandbox/run"
chmod 700 "$sandbox/run"
export HOME="$sandbox/home"
export XDG_CONFIG_HOME="$sandbox/home/.config"
export XDG_DATA_HOME="$sandbox/home/.local/share"
export XDG_STATE_HOME="$sandbox/home/.local/state"
export XDG_CACHE_HOME="$sandbox/home/.cache"
export XDG_RUNTIME_DIR="$sandbox/run"
export GOATTY_SOCKET="$sandbox/run/goattyd.sock"

xvfb=
cleanup() {
  "$goattyd" stop >/dev/null 2>&1 || true
  [ -z "$xvfb" ] || kill "$xvfb" 2>/dev/null || true
  rm -rf "$sandbox"
}
trap cleanup EXIT

if [ "$(uname -s)" = Linux ] && [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
  unset WAYLAND_DISPLAY
  display=99
  Xvfb ":$display" -screen 0 1280x800x24 -nolisten tcp >"$sandbox/xvfb.log" 2>&1 &
  xvfb=$!
  i=0
  while [ ! -S "/tmp/.X11-unix/X$display" ]; do
    if ! kill -0 "$xvfb" 2>/dev/null || [ "$i" -ge 100 ]; then
      cat "$sandbox/xvfb.log" >&2
      echo "gui-smoke: Xvfb didn't start" >&2
      exit 1
    fi
    i=$((i + 1))
    sleep 0.1
  done
  export DISPLAY=":$display"
fi

echo "gui-smoke: $goatty --smoke-test"
# goatty gives up by itself after 90s; this is in case even that hangs.
# (macOS has no timeout(1): there the job's timeout applies.)
status=0
if command -v timeout >/dev/null; then
  timeout -k 10 150 "$goatty" --smoke-test || status=$?
else
  "$goatty" --smoke-test || status=$?
fi
if [ "$status" -ne 0 ]; then
  echo "gui-smoke: goatty exited with $status before drawing its first window" >&2
  exit "$status"
fi
echo "gui-smoke: ok"
