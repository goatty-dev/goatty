#!/usr/bin/env python3
"""Make the MSI's dialog art (packaging/windows/dialog.bmp, banner.bmp) from
the goatty icon (packaging/windows/goatty.ico, itself made from the brand SVG).
Needs Pillow. Run it when the logo changes:
  python scripts/make-installer-art.py
WiX shows the left 164 px of the 493x312 dialog bitmap beside the Welcome and
Exit pages; the banner (493x58) tops the other pages, with its text on the left.
"""
from pathlib import Path

from PIL import Image

pk = Path(__file__).resolve().parent.parent / "packaging" / "windows"
BG = (10, 10, 12, 255)
ORANGE = (255, 90, 0, 255)
WHITE = (255, 255, 255, 255)

logo = Image.open(pk / "goatty.ico").ico.getimage((256, 256)).convert("RGBA")


def paste_center(canvas, img, cx, cy):
    canvas.alpha_composite(img, (cx - img.width // 2, cy - img.height // 2))


# Dialog: a dark panel (164 px) with the logo; white elsewhere, where WixUI
# draws its text.
dialog = Image.new("RGBA", (493, 312), WHITE)
dialog.alpha_composite(Image.new("RGBA", (164, 312), BG), (0, 0))
dialog.alpha_composite(Image.new("RGBA", (2, 312), ORANGE), (162, 0))
paste_center(dialog, logo.resize((128, 128), Image.Resampling.LANCZOS), 81, 156)
dialog.convert("RGB").save(pk / "dialog.bmp")

# Banner: white with the logo on the right, where WixUI leaves room.
banner = Image.new("RGBA", (493, 58), WHITE)
paste_center(banner, logo.resize((44, 44), Image.Resampling.LANCZOS), 493 - 32, 29)
banner.convert("RGB").save(pk / "banner.bmp")
