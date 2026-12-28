#!/usr/bin/env python3
"""Turns goatty's icons (Lucide's, 24 x 24, stroked) into vector drawables.

    scripts/icons.py ../goatty/crates/goatty-app/assets/icons

Which ones: the drawables that are there already, and names given after the
directory.
"""
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

OUT = Path(__file__).parent.parent / "android/app/src/main/res/drawable"


def f(v):
    return f"{float(v):.4f}".rstrip("0").rstrip(".")


def path_of(e):
    a = e.attrib
    n = lambda k: float(a.get(k, 0))
    match e.tag.split("}")[1]:
        case "path":
            return a["d"]
        case "circle":
            x, y, r = n("cx"), n("cy"), n("r")
            return f"M{f(x - r)},{f(y)}a{f(r)},{f(r)} 0 1,0 {f(2 * r)},0a{f(r)},{f(r)} 0 1,0 {f(-2 * r)},0"
        case "ellipse":
            x, y, rx, ry = n("cx"), n("cy"), n("rx"), n("ry")
            return f"M{f(x - rx)},{f(y)}a{f(rx)},{f(ry)} 0 1,0 {f(2 * rx)},0a{f(rx)},{f(ry)} 0 1,0 {f(-2 * rx)},0"
        case "line":
            return f"M{a['x1']},{a['y1']}L{a['x2']},{a['y2']}"
        case "polyline" | "polygon" as tag:
            points = re.findall(r"-?[\d.]+", a["points"])
            pairs = [f"{x},{y}" for x, y in zip(points[::2], points[1::2])]
            return "M" + "L".join(pairs) + ("Z" if tag == "polygon" else "")
        case "rect":
            x, y, w, h = n("x"), n("y"), n("width"), n("height")
            r = float(a.get("rx", a.get("ry", 0)))
            if not r:
                return f"M{f(x)},{f(y)}h{f(w)}v{f(h)}h{f(-w)}Z"
            arc = lambda dx, dy: f"a{f(r)},{f(r)} 0 0,1 {f(dx)},{f(dy)}"
            return (
                f"M{f(x + r)},{f(y)}h{f(w - 2 * r)}{arc(r, r)}v{f(h - 2 * r)}{arc(-r, r)}"
                f"h{f(2 * r - w)}{arc(-r, -r)}v{f(2 * r - h)}{arc(r, -r)}Z"
            )
        case tag:
            raise SystemExit(f"<{tag}> isn't supported")


def convert(svg: Path):
    root = ET.parse(svg).getroot()
    box = root.attrib["viewBox"].split()
    lines = []
    for e in root.iter():
        if e is root or e.tag.endswith(("}title", "}g")):
            continue
        fill = e.attrib.get("fill", root.attrib.get("fill"))
        stroke = e.attrib.get("stroke", root.attrib.get("stroke"))
        look = ""
        if fill not in (None, "none"):
            look += ' android:fillColor="#fff"'
        if stroke not in (None, "none"):
            width = e.attrib.get("stroke-width", root.attrib.get("stroke-width", "1"))
            look += f' android:strokeColor="#fff" android:strokeWidth="{width}" android:strokeLineCap="round" android:strokeLineJoin="round"'
        lines.append(f'    <path{look or " android:fillColor=\"#fff\""} android:pathData="{path_of(e)}" />')
    return (
        '<vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="24dp" android:height="24dp"\n'
        f'    android:viewportWidth="{box[2]}" android:viewportHeight="{box[3]}">\n' + "\n".join(lines) + "\n</vector>\n"
    )


def main():
    source = Path(sys.argv[1])
    names = {p.stem.removeprefix("ic_").replace("_", "-") for p in OUT.glob("ic_*.xml")} | set(sys.argv[2:])
    for name in sorted(names):
        svg = source / f"{name}.svg"
        if svg.exists():
            (OUT / f"ic_{name.replace('-', '_')}.xml").write_text(convert(svg))
        else:
            print(f"{name}: not in {source}")


main()
