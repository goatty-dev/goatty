#!/usr/bin/env python3
"""Refuses typographic ornaments in what the app says.

    scripts/ui-text.py

Dashes, arrows, dots, ellipses and curly quotes standing in for layout look
like text nobody designed. Use an icon, a Pill, a second line or another
sentence. A line that needs such a sign for real ends with `// ui-text: why`.
"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLACES = ["android/app/src/main", "android/terminal/src/main", "ios/App", "ios/Terminal", "core/crates/goatty-mobile-core/src"]
# Dashes, bullets, ellipsis, quotes, x-like signs, arrows, technical signs, shapes, dingbats.
BAD = re.compile("[\u2010-\u2015\u2018-\u2022\u2026\u2032-\u203a\u00b7\u00d7\u2190-\u21ff\u2300-\u23ff\u25a0-\u25ff\u2600-\u27bf\u2b00-\u2bff]")
STRING = re.compile(r'"""(.*?)"""|"((?:\\.|[^"\\\n])*)"', re.S)


def strings(path: Path):
    text = path.read_text()
    if path.suffix == ".xml":
        # Only the texts, not what comments say about them.
        text = re.sub(r"<!--.*?-->", lambda m: "\n" * m[0].count("\n"), text, flags=re.S)
        yield from ((text[: m.start()].count("\n") + 1, m[0]) for m in re.finditer(r">[^<]+<|android:\w+=\"[^\"]*\"", text))
        return
    if path.suffix == ".rs":
        text = text.split("#[cfg(test)]\nmod tests")[0]
    text = re.sub(r"(?m)^[ \t]*(//|\*|/\*).*$", "", text)
    for m in STRING.finditer(text):
        yield text[: m.start()].count("\n") + 1, m[1] or m[2] or ""


def main():
    wrong = 0
    for place in PLACES:
        for path in sorted((ROOT / place).rglob("*")):
            if path.suffix not in (".kt", ".rs", ".swift", ".xml"):
                continue
            lines = path.read_text().split("\n")
            for n, s in strings(path):
                signs = set(BAD.findall(s)) | {c for c in BAD.findall(re.sub(r"\\u\{?([0-9a-fA-F]{4})\}?", lambda m: chr(int(m[1], 16)), s))}
                if signs and "ui-text:" not in lines[n - 1]:
                    wrong += 1
                    print(f"{path.relative_to(ROOT)}:{n}: {' '.join(sorted(signs))} in {s.strip()[:80]!r}")
    sys.exit(f"{wrong} texts with typographic ornaments" if wrong else 0)


if __name__ == "__main__":
    main()
