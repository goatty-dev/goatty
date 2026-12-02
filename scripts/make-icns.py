#!/usr/bin/env python3
"""Make packaging/macos/goatty.icns from packaging/macos/icon.svg.

Needs rsvg-convert (librsvg). Run it when the logo changes and commit the
result: the macOS release builds use the committed .icns (scripts/package-macos.sh).

    scripts/make-icns.py [SVG] [ICNS]
"""

import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# (type, pixels): PNG entries macOS reads since 10.7, 1x and 2x.
ENTRIES = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"icp6", 64),
    (b"ic07", 128),
    (b"ic08", 256),
    (b"ic09", 512),
    (b"ic10", 1024),  # 512@2x
    (b"ic11", 32),  # 16@2x
    (b"ic12", 64),  # 32@2x
    (b"ic13", 256),  # 128@2x
    (b"ic14", 512),  # 256@2x
]


def main() -> None:
    svg = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "packaging/macos/icon.svg"
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "packaging/macos/goatty.icns"
    chunks = []
    with tempfile.TemporaryDirectory() as tmp:
        for kind, px in ENTRIES:
            png = Path(tmp) / f"{px}.png"
            if not png.exists():
                subprocess.run(["rsvg-convert", "-w", str(px), "-h", str(px), "-o", str(png), str(svg)], check=True)
            data = png.read_bytes()
            chunks.append(kind + struct.pack(">I", len(data) + 8) + data)
    body = b"".join(chunks)
    out.write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)
    print(f"{out} ({out.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
