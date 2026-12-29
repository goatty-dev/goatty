#!/usr/bin/env bash
# The changelog: website/src/content/changelog/VERSION.md, one file per stable
# release. The website shows it at /changelog and release.yml puts it at the
# top of the GitHub release (docs/releasing.md#changelog).
#
#   scripts/changelog.sh draft 0.5.0   start the file, with the merged pull requests to write it from
#   scripts/changelog.sh notes 0.5.0   print it for the GitHub release; fails if it's missing or a draft
#   scripts/changelog.sh check         every file is written, and so is the one for a stable Cargo.toml version
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
dir="$root/website/src/content/changelog"
site=https://goatty.leon-goett.workers.dev

draft() {
    local version=$1 file="$dir/$1.md" previous prs=
    [ ! -e "$file" ] || { echo "$file exists already" >&2; return 0; }
    # Since the last stable release: what people on it get, pre-releases included.
    if previous=$(gh api 'repos/{owner}/{repo}/releases/latest' --jq .tag_name); then
        prs=$(gh api 'repos/{owner}/{repo}/releases/generate-notes' -f tag_name="v$version" \
            -f target_commitish=main -f previous_tag_name="$previous" --jq .body |
            sed -nE 's/^\* (.*) by @[^ ]+ in .*\/pull\/([0-9]+)$/- \1 (#\2)/p' |
            grep -vE '^- (Release v|build\(deps\)|ci|test)' | sed 's/-->/-- >/g') || prs=
    fi
    [ -n "$prs" ] || echo "couldn't list the merged pull requests; write the changelog without them" >&2
    mkdir -p "$dir"
    cat >"$file" <<EOF
---
date: $(date +%F)
---

<!-- draft
Write what changed for users below and delete this comment and the headings
you don't need. CI fails until then. Merged since ${previous:-the last release}:

$prs
-->

### New

### Better

### Fixed
EOF
    echo "$file"
}

notes() {
    local file="$dir/$1.md" body
    [ -e "$file" ] || { echo "no changelog for $1 (${file#"$root/"})" >&2; return 1; }
    # Without the front matter and the blank lines after it.
    body=$(awk 'NR == 1 && /^---/ { front = 1; next } front && /^---/ { front = 0; next } front { next } NF { text = 1 } text' "$file")
    if grep -q '<!--' <<<"$body" || ! grep -qvE '^(#.*|[[:space:]]*)$' <<<"$body"; then
        echo "${file#"$root/"} is still a draft" >&2
        return 1
    fi
    # Links within the website don't work on GitHub.
    printf '%s\n' "$body" | sed "s|](/|]($site/|g"
}

check() {
    local failed=0 file version
    for file in "$dir"/*.md; do
        notes "$(basename "$file" .md)" >/dev/null || failed=1
    done
    version=$("$root/scripts/version.sh")
    case $version in
        *-*) ;;
        *) [ -e "$dir/$version.md" ] || { notes "$version" || failed=1; } ;;
    esac
    return $failed
}

case "${1:-}:$#" in
    draft:2 | notes:2) "$1" "${2#v}" ;;
    check:1) check ;;
    *) sed -n '2,9s/^# \{0,1\}//p' "$0" >&2; exit 2 ;;
esac
