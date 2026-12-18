"""Draws the app icon: assets/icon.png (256 px) and assets/icon.ico.

A blue tile with a white wireframe box in 3D and an orange dimension
line under it: 2D drawing and 3D in one picture. Plain shapes only.
Run: python scripts/make_icon.py  (needs Pillow)
"""
from pathlib import Path
from PIL import Image, ImageDraw

S = 1024  # drawn large, scaled down for smooth edges
root = Path(__file__).resolve().parent.parent
im = Image.new("RGBA", (S, S), (0, 0, 0, 0))
d = ImageDraw.Draw(im)

# Tile with a soft top-to-bottom gradient.
tile = Image.new("RGBA", (S, S))
td = ImageDraw.Draw(tile)
for y in range(S):
    t = y / S
    td.line([(0, y), (S, y)], fill=(int(46 + 10 * t), int(120 - 40 * t), int(235 - 55 * t), 255))
mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(mask).rounded_rectangle([40, 40, S - 40, S - 40], radius=200, fill=255)
im.paste(tile, (0, 0), mask)

# Isometric box: front corner low in the middle.
cx, cy, a = S / 2, 610, 250
dx, dy = a * 0.866, a * 0.5
bottom = (cx, cy)
left = (cx - dx, cy - dy)
right = (cx + dx, cy - dy)
back = (cx, cy - 2 * dy)
up = lambda p: (p[0], p[1] - a)
W = (255, 255, 255, 255)
w = 34
# Top face filled a little lighter, so it reads as a solid.
d.polygon([up(bottom), up(left), up(back), up(right)], fill=(255, 255, 255, 60))
for p, q in [(bottom, left), (bottom, right), (bottom, up(bottom)), (left, up(left)), (right, up(right)),
             (up(bottom), up(left)), (up(bottom), up(right)), (up(left), up(back)), (up(right), up(back))]:
    d.line([p, q], fill=W, width=w)
for p in [bottom, left, right, up(bottom), up(left), up(right), up(back)]:
    d.ellipse([p[0] - w / 2, p[1] - w / 2, p[0] + w / 2, p[1] + w / 2], fill=W)

# Dimension line under the box, with end ticks.
O = (255, 168, 60, 255)
y = 800
x0, x1 = cx - dx, cx + dx
d.line([(x0, y), (x1, y)], fill=O, width=26)
for x in (x0, x1):
    d.line([(x - 28, y + 28), (x + 28, y - 28)], fill=O, width=26)
    d.line([(x, y - 60), (x, y + 40)], fill=O, width=18)

out = im.resize((256, 256), Image.LANCZOS)
(root / "assets").mkdir(exist_ok=True)
out.save(root / "assets" / "icon.png")
out.save(root / "assets" / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("wrote assets/icon.png, assets/icon.ico")

# Microsoft Store (MSIX) logos, in assets/msix. The tile already has its
# own margin; on wide tiles it sits in the middle of a transparent strip.
msix = root / "assets" / "msix"
msix.mkdir(exist_ok=True)
def logo(name, w, h=None):
    h = h or w
    side = min(w, h)
    canvas = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    canvas.paste(im.resize((side, side), Image.LANCZOS), ((w - side) // 2, (h - side) // 2))
    canvas.save(msix / name)
logo("StoreLogo.png", 50)
logo("Square44x44Logo.png", 44)
logo("Square150x150Logo.png", 150)
logo("Wide310x150Logo.png", 310, 150)
logo("Square310x310Logo.png", 310)
logo("SmallTile.png", 71)
# Taskbar and Start list sizes, drawn as they are (no plate behind).
for s in (16, 24, 32, 48, 256):
    logo(f"Square44x44Logo.targetsize-{s}.png", s)
    logo(f"Square44x44Logo.targetsize-{s}_altform-unplated.png", s)
print("wrote assets/msix/*.png")
