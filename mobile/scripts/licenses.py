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


def packages():
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform=aarch64-linux-android"], cwd=ROOT / "core"))
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    by_id = {p["id"]: p for p in meta["packages"]}
    # What's linked into the app: no build scripts, macros or tests.
    todo = [p["id"] for p in meta["packages"] if p["name"] == "goatty-mobile-ffi"]
    seen = set()
    while todo:
        at = todo.pop()
        if at in seen:
            continue
        seen.add(at)
        for dep in nodes[at]["deps"]:
            target = by_id[dep["pkg"]]
            macro = any("proc-macro" in t["kind"] for t in target["targets"])
            if not macro and any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    return sorted((by_id[i] for i in seen), key=lambda p: (p["name"], p["version"]))


def texts(package):
    base = pathlib.Path(package["manifest_path"]).parent
    found = sorted(f for f in base.iterdir() if f.is_file() and re.match(r"(?i)(licen[cs]e|copying|notice|copyright)", f.name))
    return [f.read_text(errors="replace").strip() for f in found]


def main():
    refused, shared = [], {}
    names = []
    for p in packages():
        if p["name"].startswith(("goatty-mobile", "goatty-ssh")):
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
