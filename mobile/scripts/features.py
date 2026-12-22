#!/usr/bin/env python3
"""Checks that docs/features.md names everything goatty has.

    scripts/features.py ../goatty

Every action, setting and protocol message in the given goatty checkout must
appear in the document, and every box there needs a milestone.
"""

import pathlib
import re
import sys

DOCS = pathlib.Path(__file__).resolve().parent.parent / "docs"
BOX = re.compile(r"- \[[ x]\] ")
TAGGED = re.compile(r"- \[[ x]\] \*\*((Same|Adapted|New|Later) · )?M\d\*\*")


def body(text: str, start: str, end: str) -> str:
    i = text.index(start)
    j = text.find(end, i + len(start))
    return text[i: j if j >= 0 else len(text)]


def fields(source: str) -> dict:
    return {name: re.findall(r"^    pub ([a-z_0-9]+): ([^\n]+),", inner, re.M)
            for name, inner in re.findall(r"^pub struct (\w+) \{\n(.*?)^\}", source, re.M | re.S)}


def main():
    crates = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "../goatty") / "crates"
    read = lambda p: (crates / p).read_text()
    features = (DOCS / "features.md").read_text()
    known = set(re.findall(r"`([^`\n]+)`", features))
    missing = [f"action {a}" for a in re.findall(r'ActionInfo \{ name: "([^"]+)"', read("goatty-config/src/keys.rs")) if a not in known]

    messages = read("goatty-proto/src/msg.rs")
    for enum, section in (("ClientMsg", "### Client to daemon"), ("ServerMsg", "### Daemon to client")):
        variants = re.findall(r"^    ([A-Z]\w+)", body(messages, "pub enum " + enum, "\n}\n"), re.M)
        listed = set(re.findall(r"`([^`]+)`", body(features, section, "\n##")))
        missing += [f"{enum}::{v}" for v in variants if v not in listed]
        missing += [f"{enum}::{v} (gone from goatty)" for v in sorted(listed - set(variants))]

    structs = {}
    for f in ("client.rs", "host.rs", "theme.rs", "prompt/mod.rs"):
        structs |= fields(read("goatty-config/src/" + f))

    def walk(name, prefix=""):
        for key, kind in structs[name]:
            if kind.strip() in structs and kind.strip() != "Padding":
                yield from walk(kind.strip(), prefix + key + ".")
            else:
                yield prefix + key

    for root in ("ClientSettings", "HostSettings"):
        missing += [f"{root} {k}" for k in walk(root) if k not in known and not any(x.startswith(k + ".") for x in known)]
    # The iOS list at the end has its own milestone.
    untagged = [line for line in features.split("\n## ")[:-1] for line in line.split("\n") if BOX.match(line) and not TAGGED.match(line)]
    missing += [f"no milestone: {line}" for line in untagged]

    done, open_ = features.count("- [x]"), features.count("- [ ]")
    print(f"{done} of {done + open_} boxes ticked")
    if missing:
        sys.exit("docs/features.md lacks:\n  " + "\n  ".join(missing))


if __name__ == "__main__":
    main()
