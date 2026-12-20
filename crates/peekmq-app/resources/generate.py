"""Regenerate the icon files next to this script from peekmq.svg.

Needs Python with cairosvg and Pillow: python generate.py
"""

import io
import os

import cairosvg
from PIL import Image

r = os.path.dirname(os.path.abspath(__file__))
src = open(f"{r}/peekmq.svg").read()
# Windows and Linux icons use less margin than the macOS grid.
tight = src.replace('viewBox="0 0 1024 1024"', 'viewBox="40 40 944 944"')
def render(svg, s):
    return Image.open(io.BytesIO(cairosvg.svg2png(bytestring=svg.encode(), output_width=s, output_height=s))).convert("RGBA")
sizes = [256, 128, 64, 48, 32, 24, 16]
ims = [render(tight, s) for s in sizes]
ims[0].save(f"{r}/peekmq.ico", format="ICO", sizes=[(s, s) for s in sizes], append_images=ims[1:])
render(tight, 256).save(f"{r}/peekmq.png")
# The title bar shows it at about 20 px, sharp up to 3x scaling.
render(tight, 64).save(f"{r}/peekmq-64.png")
mac = [render(src, s) for s in (1024, 512, 256, 128, 64, 32, 16)]
mac[0].save(f"{r}/peekmq.icns", format="ICNS", append_images=mac[1:])
