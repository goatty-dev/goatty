#!/usr/bin/env python3
"""Puts the goattyds of a goatty release into the app, which installs only those.

    scripts/pin-goattyd.py            the release of the version in Cargo.toml
    scripts/pin-goattyd.py 0.4.7
    scripts/pin-goattyd.py --if-released    nothing to do if there's none yet
    scripts/pin-goattyd.py --from DIR       files about to be released

The release workflow does it for the apps it builds. Needs an authenticated
`gh`, except with --from.
"""

import argparse
import hashlib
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


def released(version):
    """Name to size and SHA-256, or None if there's no such release."""
    out = subprocess.run(["gh", "release", "view", f"v{version}", "-R", "goatty-dev/goatty", "--json", "assets"], capture_output=True, text=True)
    if out.returncode:
        if "release not found" in out.stderr:
            return None
        sys.exit(out.stderr)
    return {a["name"]: (a["size"], a["digest"].removeprefix("sha256:")) for a in json.loads(out.stdout)["assets"]}


def main():
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("version", nargs="?")
    args.add_argument("--if-released", action="store_true")
    args.add_argument("--from", dest="files", type=pathlib.Path)
    args = args.parse_args()
    version = args.version or subprocess.check_output([ROOT / "scripts/version.sh"], text=True).strip()
    if args.files:
        assets = {f.name: (f.stat().st_size, hashlib.sha256(f.read_bytes()).hexdigest()) for f in args.files.iterdir() if f.is_file()}
    else:
        assets = released(version)
        if assets is None:
            if args.if_released:
                print(f"goatty {version} isn't released")
                return
            sys.exit(f"goatty {version} isn't released")
    lines = []
    for target in TARGETS:
        size, digest = assets[f"goattyd-{target}" + (".exe" if target.endswith("-windows") else "")]
        assert re.fullmatch("[0-9a-f]{64}", digest), (target, digest)
        lines.append(f'    Build {{ target: "{target}", size: {size:_}, sha256: "{digest}" }},\n')
    text = INSTALL.read_text()
    text = replace(r'^const PINNED: &str = "[^"]*";', f'const PINNED: &str = "{version}";', text)
    text = replace(r"^const BUILDS: &\[Build\] = &\[\n.*?^\];", "const BUILDS: &[Build] = &[\n" + "".join(lines) + "];", text)
    INSTALL.write_text(text)
    print(f"goattyd {version}")


if __name__ == "__main__":
    main()
