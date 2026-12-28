#!/usr/bin/env python3
"""Puts the goattyds of a goatty release into the app, which installs only those.

    scripts/pin-goattyd.py            the release of the version in Cargo.toml
    scripts/pin-goattyd.py 0.4.7

Run it after a release. Needs an authenticated `gh`.
"""

import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent.parent
INSTALL = ROOT / "crates/goatty-mobile-core/src/install.rs"
TARGETS = ["aarch64-linux", "aarch64-macos", "x86_64-linux", "x86_64-macos", "x86_64-windows"]


def replace(pattern, new, text):
    text, n = re.subn(pattern, lambda _: new, text, flags=re.M | re.S)
    assert n == 1, f"{pattern} is in {INSTALL.name} {n} times"
    return text


def main():
    version = sys.argv[1] if len(sys.argv) > 1 else subprocess.check_output([ROOT / "scripts/version.sh"], text=True).strip()
    release = subprocess.check_output(["gh", "release", "view", f"v{version}", "-R", "goatty-dev/goatty", "--json", "assets"])
    assets = {a["name"]: a for a in json.loads(release)["assets"]}
    lines = []
    for target in TARGETS:
        asset = assets[f"goattyd-{target}" + (".exe" if target.endswith("-windows") else "")]
        kind, digest = asset["digest"].split(":")
        assert kind == "sha256" and re.fullmatch("[0-9a-f]{64}", digest), asset
        lines.append(f'    Build {{ target: "{target}", size: {asset["size"]:_}, sha256: "{digest}" }},\n')
    text = INSTALL.read_text()
    text = replace(r'^const PINNED: &str = "[^"]*";', f'const PINNED: &str = "{version}";', text)
    text = replace(r"^const BUILDS: &\[Build\] = &\[\n.*?^\];", "const BUILDS: &[Build] = &[\n" + "".join(lines) + "];", text)
    INSTALL.write_text(text)
    print(f"goattyd {version}")


if __name__ == "__main__":
    main()
