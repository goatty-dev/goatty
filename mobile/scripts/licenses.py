#!/usr/bin/env python3
"""Collects the licences of the Rust libraries in the app.

Writes android/app/src/main/assets/licenses/Rust-libraries.txt for the About
screen. Fails when a library has a licence that isn't on the list below, so
nothing under the GPL or AGPL gets in. With --check, it only looks whether the
file is up to date.
"""

import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "android/app/src/main/assets/licenses/Rust-libraries.txt"
ALLOWED = {
    "MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-1-Clause", "BSD-2-Clause", "BSD-3-Clause", "ISC",
    "Zlib", "Unicode-3.0", "Unicode-DFS-2016", "CC0-1.0", "0BSD", "BSL-1.0", "MPL-2.0", "Unlicense", "OpenSSL", "CDLA-Permissive-2.0",
}


def allowed(expression: str) -> bool:
    """`A OR B` needs one of them, `A AND B` both. Parentheses are rare and flat."""
    text = expression.replace("/", " OR ")
    while m := re.search(r"\(([^()]*)\)", text):
        text = text[: m.start()] + ("MIT" if allowed(m[1]) else "refused") + text[m.end():]
    return any(all(part.strip() in ALLOWED for part in one.split(" AND ")) for one in text.split(" OR "))


def cargo(*args):
    return subprocess.check_output(["cargo", *args, "--locked"], cwd=ROOT.parent, text=True)


def packages():
    target = "aarch64-linux-android"
    # What's linked into the app: no build scripts, macros or tests. `cargo
    # metadata` alone would add what only the desktop's features need.
    tree = cargo("tree", "-p", "goatty-mobile-ffi", "--target", target, "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    linked = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
    meta = json.loads(cargo("metadata", "--format-version=1", f"--filter-platform={target}"))
    found = [p for p in meta["packages"] if (p["name"], "v" + p["version"]) in linked]
    assert len(found) == len(linked), "cargo tree and cargo metadata disagree"
    return sorted(found, key=lambda p: (p["name"], p["version"]))


def texts(package):
    base = pathlib.Path(package["manifest_path"]).parent
    found = sorted(f for f in base.iterdir() if f.is_file() and re.match(r"(?i)(licen[cs]e|copying|notice|copyright)", f.name))
    return [f.read_text(errors="replace").strip() for f in found]


def main():
    refused, shared = [], {}
    names = []
    for p in packages():
        if p["name"].startswith("goatty-"):
            continue
        licence = p.get("license") or "unknown"
        if not allowed(licence):
            refused.append(f"{p['name']} {p['version']}: {licence}")
        names.append(f"{p['name']} {p['version']}: {licence}")
        for text in texts(p):
            # The same text with another line length is the same licence.
            shared.setdefault(re.sub(r"\s+", " ", text), (text, []))[1].append(f"{p['name']} {p['version']}")
    if refused:
        sys.exit("Licences that aren't allowed:\n  " + "\n  ".join(refused))
    parts = ["Libraries in goatty's core", "\n".join(names)]
    for text, users in sorted(shared.values(), key=lambda v: v[1]):
        parts += ["-" * 40, "For " + ", ".join(users) + ":", text]
    # Blank lines separate the paragraphs of the About screen.
    new = "\n\n".join(parts) + "\n"
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text() != new:
            sys.exit(f"{OUT.relative_to(ROOT)} is out of date. Run scripts/licenses.py.")
        print(f"{len(names)} libraries, all fine")
        return
    OUT.write_text(new)
    print(f"{len(names)} libraries, {len(shared)} different texts, {len(new) // 1024} KB")


if __name__ == "__main__":
    main()
