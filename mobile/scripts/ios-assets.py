#!/usr/bin/env python3
"""Makes the iPhone app's pictures from the Android app's, so there's one set.

    scripts/ios-assets.py [ios/build]

Writes `Assets.xcassets`, `Icon.swift` with a name for every icon, and
`Version.xcconfig` with goatty's version. The
agents' logos and the app's icon are drawn by `ios-pictures.swift`, on a Mac;
without one they're missing.
"""
import json
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RES = ROOT / "android/app/src/main/res"
OUT = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "ios/build"
A = "{http://schemas.android.com/apk/res/android}"
INFO = {"author": "xcode", "version": 1}
WORDS = {"repeat", "import", "switch", "case"}


def color(value):
    """Android's #argb is SVG's color and an opacity."""
    value = value[1:]
    if len(value) in (3, 4):
        value = "".join(c * 2 for c in value)
    return ("#" + value[-6:], int(value[:2], 16) / 255 if len(value) == 8 else 1)


def inside(node):
    out = []
    for e in node:
        a = {k.removeprefix(A): v for k, v in e.attrib.items()}
        if e.tag == "group":
            px, py = a.get("pivotX", "0"), a.get("pivotY", "0")
            out.append(f'<g transform="translate({px} {py}) translate({a.get("translateX", 0)} {a.get("translateY", 0)}) '
                       f'rotate({a.get("rotation", 0)}) scale({a.get("scaleX", 1)} {a.get("scaleY", 1)}) translate(-{px} -{py})">')
            out += inside(e) + ["</g>"]
            continue
        if e.tag != "path":
            sys.exit(f"{e.tag} isn't known")
        s = [f'd="{a["pathData"]}"']
        fill, opacity = color(a["fillColor"]) if "fillColor" in a else ("none", 1)
        s.append(f'fill="{fill}"' + (f' fill-opacity="{opacity:.3f}"' if opacity < 1 else ""))
        if a.get("fillType") == "evenOdd":
            s.append('fill-rule="evenodd"')
        if "strokeColor" in a:
            stroke, opacity = color(a["strokeColor"])
            s.append(f'stroke="{stroke}" stroke-width="{a.get("strokeWidth", 1)}" stroke-linecap="{a.get("strokeLineCap", "butt")}" '
                     f'stroke-linejoin="{a.get("strokeLineJoin", "miter")}"' + (f' stroke-opacity="{opacity:.3f}"' if opacity < 1 else ""))
        out.append(f"<path {' '.join(s)}/>")
    return out


def svg(path, size=None, behind=""):
    v = ET.parse(path).getroot()
    w, h = v.get(A + "viewportWidth"), v.get(A + "viewportHeight")
    size = size or v.get(A + "width").removesuffix("dp")
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" viewBox="0 0 {w} {h}" fill="none">'
            + behind + "".join(inside(v)) + "</svg>\n")


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def version():
    """goatty's version as Apple wants it: numbers only, and a build number that
    rises with every version. As in android/app/build.gradle.kts."""
    text = subprocess.check_output([ROOT.parent / "scripts/version.sh"], text=True).strip()
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?", text)
    if not m:
        sys.exit(f"no build number for {text}: it's neither X.Y.Z nor X.Y.Z-rc.N")
    major, minor, patch, rc = (int(n) if n else 99 for n in m.groups())
    build = ((major * 100 + minor) * 100 + patch) * 100 + rc
    return f"// Written by scripts/ios-assets.py\nMARKETING_VERSION = {major}.{minor}.{patch}\nCURRENT_PROJECT_VERSION = {build}\n"


def main():
    write(OUT / "Version.xcconfig", version())
    assets = OUT / "Assets.xcassets"
    shutil.rmtree(assets, ignore_errors=True)
    write(assets / "Contents.json", json.dumps({"info": INFO}))
    names = []
    for path in sorted((RES / "drawable").glob("*.xml")):
        name = path.stem
        if name == "goatty_launcher":
            continue
        icon = name.startswith("ic_")
        write(assets / f"{name}.imageset/{name}.svg", svg(path))
        write(assets / f"{name}.imageset/Contents.json", json.dumps({
            "images": [{"filename": f"{name}.svg", "idiom": "universal"}], "info": INFO,
            "properties": {"preserves-vector-representation": True, "template-rendering-intent": "template" if icon else "original"},
        }))
        if icon:
            names.append(name)
    lines = ["// Written by scripts/ios-assets.py", "", "/// The app's icons, all Lucide's.", "enum Icon: String, CaseIterable, Sendable {"]
    for name in names:
        case = re.sub(r"_(.)", lambda m: m[1].upper(), name.removeprefix("ic_"))
        lines.append(f'    case {f"`{case}`" if case in WORDS else case} = "{name}"')
    write(OUT / "Icon.swift", "\n".join(lines + ["}", ""]))

    logos = sorted((RES / "drawable-nodpi").glob("agent_*.webp"))
    todo = []
    for path in logos:
        name = path.stem
        write(assets / f"{name}.imageset/Contents.json", json.dumps({
            "images": [{"filename": f"{name}.png", "idiom": "universal"}], "info": INFO,
            "properties": {"template-rendering-intent": "original"},
        }))
        todo += [path, assets / f"{name}.imageset/{name}.png", 96]
    write(assets / "AppIcon.appiconset/Contents.json", json.dumps({
        "images": [{"filename": "AppIcon.png", "idiom": "universal", "platform": "ios", "size": "1024x1024"}], "info": INFO,
    }))
    write(assets / "AccentColor.colorset/Contents.json", json.dumps({
        "colors": [{"idiom": "universal", "color": {"color-space": "srgb", "components": {"red": "1.000", "green": "0.353", "blue": "0.000", "alpha": "1.000"}}}], "info": INFO,
    }))
    # What's there until the first frame: the default theme's window color.
    shade = lambda c: {"color-space": "srgb", "components": dict(zip(("red", "green", "blue", "alpha"), (*(f"0x{c[i:i + 2]}" for i in (0, 2, 4)), "1.000")))}
    write(assets / "Launch.colorset/Contents.json", json.dumps({"colors": [{"idiom": "universal", "color": shade("16161B")}], "info": INFO}))
    launcher = OUT / "AppIcon.svg"
    # The mask around an Android icon hides a third of it, an iPhone's nothing.
    text = svg(RES / "drawable/goatty_launcher.xml", 1024, '<rect width="256" height="256" fill="#16161b"/>')
    write(launcher, text.replace("scale(0.56 0.56)", "scale(0.76 0.76)"))
    todo += [launcher, assets / "AppIcon.appiconset/AppIcon.png", 1024]
    if sys.platform == "darwin":
        subprocess.run(["xcrun", "swift", ROOT / "scripts/ios-pictures.swift", *map(str, todo)], check=True)


main()
