#!/usr/bin/env bash
# Write an AUR PKGBUILD for a release archive into OUT_DIR:
# packaging/aur/PKGBUILD with the archive's version and checksum.
#
# Two AUR packages are made from it:
#   goatty-bin             stable releases only (the default)
#   goatty-prerelease-bin  every release, pre-releases included (--prerelease)
# Both provide and conflict with goatty, so either replaces the other.
#
# With --local, also copy the archive next to it and use it as the source,
# so makepkg can test the package before the release exists (release.yml).
# Usage: scripts/aur-pkgbuild.sh OUT_DIR ARCHIVE [--local] [--prerelease]
set -euo pipefail

usage() { echo "usage: $0 OUT_DIR goatty-<version>-x86_64-linux.tar.gz [--local] [--prerelease]" >&2; exit 2; }
[ $# -ge 2 ] || usage
out=$1 archive=$2
shift 2
local=false pkgname=goatty-bin
for a in "$@"; do
    case $a in
        --local) local=true ;;
        --prerelease) pkgname=goatty-prerelease-bin ;;
        *) usage ;;
    esac
done
root=$(cd "$(dirname -- "$0")/.." && pwd)

file=$(basename -- "$archive")
version=${file#goatty-}
version=${version%-x86_64-linux.tar.gz}
[ "$version" != "$file" ] || { echo "not a goatty x86_64 release archive: $file" >&2; exit 1; }
[[ $version != *-* || $local = true || $pkgname = goatty-prerelease-bin ]] ||
    { echo "$version is a pre-release; goatty-bin only follows stable releases (use --prerelease)" >&2; exit 1; }
# pacman doesn't allow '-' in pkgver, and its vercmp must sort a release
# candidate before its release: 0.4.4-rc.1 becomes 0.4.4rc.1 (a letter after
# the version sorts it lower; 0.4.4_rc.1 would sort higher than 0.4.4).
pkgver=${version/-/}
pkgver=${pkgver//-/.}
sum=$(sha256sum -- "$archive" | cut -d' ' -f1)
desc='GPU-rendered terminal with persistent sessions'
[ "$pkgname" = goatty-bin ] || desc="$desc (pre-releases included)"

mkdir -p "$out"
sed -e "s/^pkgname=.*/pkgname=$pkgname/" \
    -e "s/^_ver=.*/_ver=$version/" \
    -e "s/^pkgver=.*/pkgver=$pkgver/" \
    -e "s/^pkgrel=.*/pkgrel=1/" \
    -e "s/^pkgdesc=.*/pkgdesc='$desc'/" \
    -e "s/^sha256sums=.*/sha256sums=('$sum')/" \
    "$root/packaging/aur/PKGBUILD" >"$out/PKGBUILD"
if [ "$local" = true ]; then
    cp -- "$archive" "$out/"
    sed -i -e "s|^source=.*|source=(\"$file\")|" "$out/PKGBUILD"
fi
grep -q "^pkgname=$pkgname\$" "$out/PKGBUILD" && grep -q "^_ver=$version\$" "$out/PKGBUILD" &&
    grep -q "^pkgver=$pkgver\$" "$out/PKGBUILD" && grep -q "^sha256sums=('$sum')\$" "$out/PKGBUILD" ||
    { echo "failed to fill in $out/PKGBUILD" >&2; exit 1; }
echo "$out/PKGBUILD: $pkgname $pkgver"
