# goatty task runner: https://just.systems
# `just` lists the recipes. The nix dev shell (`nix develop`, or direnv) provides the toolchain.

[unix]
set shell := ["bash", "-euo", "pipefail", "-c"]

# Not bash on Windows: the first `bash` on PATH is usually WSL's.
[windows]
set shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-Command"]

# List the available recipes.
default:
    @just --list

# Debug build of the whole workspace.
build:
    cargo build --workspace

# Release build of the whole workspace.
release:
    cargo build --release --workspace

# Run the GUI (release build); extra arguments go to `goatty`, e.g. `just run --local`.
run *args:
    cargo run --release -p goatty-app --bin goatty -- {{args}}

# Build both `goattyd` and `goatty` (release), replace any running `goattyd` (keeping sessions), refresh shell files and launch `goatty`.
[unix]
dev *args:
    cargo build --release -p goatty-daemon --bin goattyd -p goatty-app --bin goatty
    ./target/release/goattyd restart
    ./target/release/goattyd shell refresh
    ./target/release/goattyd shell reload >/dev/null 2>&1 || true
    exec ./target/release/goatty {{args}}

# Build both `goattyd` and `goatty` (release), replace any running `goattyd`, refresh shell files and launch `goatty`.
[windows]
dev *args:
    cargo build --release -p goatty-daemon --bin goattyd -p goatty-app --bin goatty
    .\target\release\goattyd.exe restart --force
    .\target\release\goattyd.exe shell refresh
    .\target\release\goatty.exe {{args}}

# Run the daemon CLI (release build), e.g. `just daemon list`.
daemon *args:
    cargo run --release -p goatty-daemon --bin goattyd -- {{args}}

# Unit and daemon end-to-end tests; extra arguments go to `cargo test`.
[env("TERM", "xterm-256color")]
test *args:
    cargo test --workspace {{args}}

# Format all code.
fmt:
    cargo fmt --all

# Check formatting without writing (as CI does).
fmt-check:
    cargo fmt --all --check

# Clippy with warnings denied (as CI does).
clippy:
    cargo clippy --workspace --all-targets -- -D warnings

# Everything CI checks: formatting, clippy, tests (all with --locked).
[env("TERM", "xterm-256color")]
ci:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace --locked

# Headless VT parse throughput.
bench-vt:
    cargo run --release -p goatty-term --example vtbench

# Client/daemon echo latency + flood; args: proxy | slow 2m | ssh HOST.
bench-net *args:
    cargo run --release -p goatty-daemon --example netbench -- {{args}}

# Install what the website needs and serve it on http://localhost:4815 while you edit it.
[working-directory: 'website']
website-dev:
    bun install --frozen-lockfile
    bun run dev

# What CI checks for the website.
[unix]
[working-directory: 'website']
website-check:
    bun install --frozen-lockfile
    bun run ci:check

# Install the GPUI system libraries on Debian/Ubuntu (not needed inside the nix shell).
[linux]
deps:
    ./scripts/ci-deps.sh

# macOS: build goatty.app (ad-hoc signed) into dist/ and open it (docs/macos.md); e.g. `just app --universal`.
[macos]
app *args:
    #!/usr/bin/env bash
    set -euo pipefail
    out=dist prev=
    for a in {{args}}; do [ "$prev" != --out ] || out=$a; prev=$a; done
    scripts/package-macos.sh --profile release --no-dmg {{args}}
    open "$out/goatty.app"

# Regenerate packaging/macos/goatty.icns from packaging/macos/icon.svg (needs rsvg-convert).
[unix]
icns:
    python3 scripts/make-icns.py

# Open the pull request that releases VERSION (e.g. `just bump 0.2.0`); merging it tags vVERSION and publishes.
[unix]
bump version:
    scripts/bump-version.sh {{version}}

# Open the pull request that releases VERSION (e.g. `just bump 0.2.0`); runs the script with Git for Windows' bash.
[windows]
bump version:
    $bash = Join-Path (git --exec-path) '../../../bin/bash.exe'; if (-not (Test-Path $bash)) { throw "Git for Windows' bash.exe not found at $bash" }; & $bash scripts/bump-version.sh {{version}}; exit $LASTEXITCODE

# Bump the pinned gpui-pre snapshot: edit both versions in Cargo.toml first, then run this.
update-gpui:
    cargo update -p gpui-pre -p gpui-pre-platform
