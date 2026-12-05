#!/usr/bin/env bash
# Build and package goatty for macOS: goatty.app (goatty and goattyd in
# Contents/MacOS; goattyds for remote hosts in Contents/Resources/remote: the
# static Linux ones, and with --universal one per Mac CPU), as a .dmg and a
# .zip, plus goattyd-<arch>-macos on its own (--universal), signed, and notarized
# when the credentials are there. Runs on a Mac with Xcode (the Metal shader
# compiler); release.yml runs it on macos-latest, and docs/macos.md shows
# how to use it locally.
#
#   scripts/package-macos.sh                 # this Mac's CPU, ad-hoc signed, into dist/
#   scripts/package-macos.sh --universal     # Apple silicon + Intel in one app (what releases ship)
#   scripts/package-macos.sh --profile release --no-dmg   # quicker, for trying the app
#
# Options:
#   --out DIR        where the packages go (default: dist)
#   --profile NAME   cargo profile (default: dist)
#   --universal      build aarch64 and x86_64 and join them with lipo
#   --no-build       package what's already built in target/<target>/<profile>/
#   --remote DIR     static goattyds for remote hosts to bundle, goattyd-<arch>-linux
#                    (default: remote/ when it exists; release.yml downloads them there)
#   --no-dmg         only goatty.app and the .zip
#
# Signing and notarization come from the environment (release.yml sets them
# from repository secrets, docs/releasing.md):
#   MACOS_SIGN_IDENTITY   a "Developer ID Application: … (TEAMID)" identity in the
#                         keychain. Without it, everything is signed ad hoc: it runs
#                         where it was built, but Gatekeeper blocks a downloaded copy.
#   MACOS_NOTARY_KEY      path to an App Store Connect API key (.p8), with
#   MACOS_NOTARY_KEY_ID   its key id and
#   MACOS_NOTARY_ISSUER   issuer id: notarize and staple the app and the .dmg.
set -euo pipefail

cd "$(dirname -- "$0")/.."

out=dist
profile=dist
universal=false
build=true
remote_dir=
dmg=true
while [ $# -gt 0 ]; do
    case $1 in
        --out) out=$2; shift 2 ;;
        --profile) profile=$2; shift 2 ;;
        --universal) universal=true; shift ;;
        --no-build) build=false; shift ;;
        --remote) remote_dir=$2; shift 2 ;;
        --no-dmg) dmg=false; shift ;;
        -h | --help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        *) echo "unknown option: $1 (see --help)" >&2; exit 1 ;;
    esac
done
[ -n "$remote_dir" ] || { [ -d remote ] && remote_dir=remote; } || true

[ "$(uname -s)" = Darwin ] || { echo "package-macos.sh runs on macOS (it needs Xcode's tools)" >&2; exit 1; }
if ! xcrun --find metal >/dev/null 2>&1; then
    echo "Xcode's Metal compiler isn't available: install Xcode (not only the Command Line Tools)" >&2
    echo "and select it: sudo xcode-select -s /Applications/Xcode.app" >&2
    exit 1
fi

version=$(scripts/version.sh)
# Info.plist's LSMinimumSystemVersion.
export MACOSX_DEPLOYMENT_TARGET=11.0

if $universal; then
    targets=(aarch64-apple-darwin x86_64-apple-darwin)
    label=universal
else
    case $(uname -m) in
        arm64) targets=(aarch64-apple-darwin); label=aarch64 ;;
        x86_64) targets=(x86_64-apple-darwin); label=x86_64 ;;
        *) echo "unsupported CPU: $(uname -m)" >&2; exit 1 ;;
    esac
fi

if $build; then
    for t in "${targets[@]}"; do
        rustup target list --installed 2>/dev/null | grep -qx "$t" || rustup target add "$t"
        cargo build --profile "$profile" --locked -p goatty-app -p goatty-daemon --target "$t"
    done
fi

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$out" "$stage/bin"

# Cargo builds the dev profile into debug/.
dir=$profile
[ "$profile" != dev ] || dir=debug

# One binary per program, with every CPU's code in it.
for b in goatty goattyd; do
    inputs=()
    for t in "${targets[@]}"; do
        f=target/$t/$dir/$b
        [ -x "$f" ] || { echo "missing $f (build it, or drop --no-build)" >&2; exit 1; }
        inputs+=("$f")
    done
    lipo -create -output "$stage/bin/$b" "${inputs[@]}"
    lipo -info "$stage/bin/$b"
    got=$("$stage/bin/$b" --version)
    [ "$got" = "$b $version" ] || { echo "$b --version says '$got', expected '$b $version'" >&2; exit 1; }
done

identity=${MACOS_SIGN_IDENTITY:--}
sign() {
    # Hardened runtime and a secure timestamp: what notarization needs.
    local flags=(--force --options runtime --entitlements packaging/macos/goatty.entitlements --sign "$identity")
    [ "$identity" = - ] || flags+=(--timestamp)
    codesign "${flags[@]}" "$@"
}

# goattyd alone, one file per CPU: for remote Macs (in the app) and for
# headless use (release assets). Signed like the app, as notarization checks
# every program in it. A single-CPU build's own goattyd serves Macs with that
# CPU (goatty_client::remote::find_bundled).
macs=()
if $universal; then
    mkdir -p "$stage/macos"
    for t in "${targets[@]}"; do
        arch=${t%%-*}
        f=$stage/macos/goattyd-$arch-macos
        lipo "$stage/bin/goattyd" -thin "$( [ "$arch" = aarch64 ] && echo arm64 || echo x86_64 )" -output "$f"
        sign "$f"
        macs+=("$f")
    done
fi

# goatty.app
app=$stage/goatty.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Apple wants numbers only in bundle versions: 0.3.0-rc.1 is 0.3.0 there.
sed "s/@VERSION@/${version%%[-+]*}/g" packaging/macos/Info.plist >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
install -m 755 "$stage/bin/goatty" "$stage/bin/goattyd" "$app/Contents/MacOS/"
install -m 644 packaging/macos/goatty.icns "$app/Contents/Resources/"
install -m 644 LICENSE-MIT LICENSE-APACHE "$app/Contents/Resources/"
if [ -n "$remote_dir" ]; then
    remotes=("$remote_dir"/goattyd-*-linux)
    [ -f "${remotes[0]}" ] || { echo "no goattyd-<arch>-linux in $remote_dir" >&2; exit 1; }
    mkdir -p "$app/Contents/Resources/remote"
    install -m 755 "${remotes[@]}" "$app/Contents/Resources/remote/"
else
    echo "no static goattyds for remote hosts (--remote DIR): this goatty.app can't install goattyd on Linux hosts" >&2
fi
if [ ${#macs[@]} -gt 0 ]; then
    mkdir -p "$app/Contents/Resources/remote"
    install -m 755 "${macs[@]}" "$app/Contents/Resources/remote/"
fi
# Inside out: the programs, then the bundle that seals them and the resources.
sign "$app/Contents/MacOS/goattyd"
sign "$app/Contents/MacOS/goatty"
sign "$app"
codesign --verify --deep --strict --verbose=2 "$app"

# Notarize when signed for real and the API key is there. A rejection fails
# the build: a release must not ship a build Gatekeeper blocks.
notary=()
if [ "$identity" != - ] && [ -n "${MACOS_NOTARY_KEY:-}" ] && [ -n "${MACOS_NOTARY_KEY_ID:-}" ] && [ -n "${MACOS_NOTARY_ISSUER:-}" ]; then
    notary=(--key "$MACOS_NOTARY_KEY" --key-id "$MACOS_NOTARY_KEY_ID" --issuer "$MACOS_NOTARY_ISSUER")
fi
notarize() {
    local result id status
    result=$(xcrun notarytool submit "$1" "${notary[@]}" --wait --timeout 30m --output-format json)
    echo "$result"
    id=$(sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' <<<"$result")
    status=$(sed -n 's/.*"status" *: *"\([^"]*\)".*/\1/p' <<<"$result")
    if [ "$status" != Accepted ]; then
        [ -z "$id" ] || xcrun notarytool log "$id" "${notary[@]}" >&2 || true
        echo "notarizing $1 failed: ${status:-no status}" >&2
        exit 1
    fi
}

zip=$out/goatty-$version-$label-macos.zip
zip_app() { rm -f "$zip"; ditto -c -k --sequesterRsrc --keepParent "$app" "$zip"; }
zip_app
notarized=false
if [ ${#notary[@]} -gt 0 ]; then
    notarize "$zip"
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    # Again, with the ticket in the app: it opens offline too.
    zip_app
    notarized=true
fi

if $dmg; then
    dmg_file=$out/goatty-$version-$label-macos.dmg
    mkdir "$stage/dmg"
    cp -R "$app" "$stage/dmg/"
    ln -s /Applications "$stage/dmg/Applications"
    rm -f "$dmg_file"
    hdiutil create -volname goatty -srcfolder "$stage/dmg" -fs HFS+ -format UDZO -ov "$dmg_file"
    if [ "$identity" != - ]; then
        codesign --force --timestamp --sign "$identity" "$dmg_file"
        if $notarized; then
            notarize "$dmg_file"
            xcrun stapler staple "$dmg_file"
        fi
    fi
fi

if [ ${#macs[@]} -gt 0 ]; then
    install -m 755 "${macs[@]}" "$out/"
fi

if [ "$identity" = - ]; then
    echo "signed ad hoc (no MACOS_SIGN_IDENTITY): runs on this Mac; a downloaded copy needs: xattr -dr com.apple.quarantine goatty.app" >&2
elif ! $notarized; then
    echo "signed but not notarized (no MACOS_NOTARY_KEY*): Gatekeeper warns about downloaded copies" >&2
fi
# For release.yml's notes and checks.
if [ -n "${GITHUB_OUTPUT:-}" ]; then
    { [ "$identity" = - ] && echo signed=false || echo signed=true; echo "notarized=$notarized"; } >>"$GITHUB_OUTPUT"
fi
rm -rf "$out/goatty.app"
cp -R "$app" "$out/goatty.app"
ls -l "$out"
