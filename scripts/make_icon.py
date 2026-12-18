"""Draws the 뚝딱 app icons: assets/icon.png (256 px), assets/icon.ico and the
Microsoft Store logos in assets/msix/ for 뚝딱 CAD, and the whole family in
assets/brand/. The same script lives in ttukttak-doc; keep the two alike.

Every 뚝딱 program uses the same icon: a rounded square in one solid
colour, the brand mark in white, and below it the program's three-letter
code. The brand mark is the letter ㄸ (from 뚝딱) in thick rounded strokes,
tilted as if knocking, with three short impact lines: the "딱!" (left
out at 16 and 24 px, where they would only blur).
Only the colour and the code change from program to program: add a line
to PROGRAMS to make a new one.

At 16, 24 and 32 px the code cannot be read, so those sizes show the mark
alone, larger.

Run: python scripts/make_icon.py  (needs Pillow)
"""
import math
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
# The program code is set in Noto Sans KR Bold. This repository does not
# carry it; ttukttak-doc does (third_party/fonts), so check that out next
# to this one, or put the font in third_party/fonts here.
FONT = next((p for p in (ROOT / "third_party" / "fonts" / "NotoSansKR-Bold.otf",
                         ROOT.parent / "ttukttak-doc" / "third_party" / "fonts" / "NotoSansKR-Bold.otf")
             if p.exists()), None)
S = 1024  # design size; everything is drawn 4x and scaled down
SS = 4

# name: (tile colour, code or None)
PROGRAMS = {
    "ttukttak": ((24, 184, 78), None),  # the brand itself
    "doc": ((16, 98, 245), "DOC"),
    "cad": ((112, 44, 214), "CAD"),
}
THIS_PROGRAM = "cad"  # what assets/icon.png and icon.ico show
ICO_SIZES = [16, 24, 32, 48, 64, 128, 256]
SMALL = 32  # this size and below: mark only

TILE_INSET, TILE_RADIUS = 40, 200


def mark_mask(size, lines=True):
    """The ㄸ with its impact lines, white on black, fitted into `size` px."""
    n = 1400 * SS // 2  # working canvas; the glyph sits on a 1000 grid inside it
    m = Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(m)
    u = n / 1400
    o = 200  # margin around the 1000 grid
    w = 150  # stroke width
    r = w * 0.42  # corner rounding

    def bar(x0, y0, x1, y1):
        d.rounded_rectangle([(x0 + o) * u, (y0 + o) * u, (x1 + o) * u, (y1 + o) * u], radius=r * u, fill=255)

    # ㄸ = two ㄷ under one top bar, set in a 700 x 520 box.
    left, top, right, bottom = 150, 240, 850, 760
    mid = 470  # where the second ㄷ starts
    bar(left, top, right, top + w)                  # top bar, shared
    bar(left, top, left + w, bottom)                # first ㄷ, stem
    bar(left, bottom - w, mid - 40, bottom)         # first ㄷ, foot
    bar(mid, top, mid + w, bottom)                  # second ㄷ, stem
    bar(mid, bottom - w, right, bottom)             # second ㄷ, foot

    # "딱!": three short strokes fanning out from the end of the top bar.
    ox, oy = right + o + 10, top + o + w * 0.5
    lw = 64
    for deg in ((-62, -22, 18) if lines else ()):
        a = math.radians(deg)
        x0, y0 = ox + 95 * math.cos(a), oy + 95 * math.sin(a)
        x1, y1 = ox + 200 * math.cos(a), oy + 200 * math.sin(a)
        d.line([(x0 * u, y0 * u), (x1 * u, y1 * u)], fill=255, width=int(lw * u))
        for x, y in ((x0, y0), (x1, y1)):
            d.ellipse([(x - lw / 2) * u, (y - lw / 2) * u, (x + lw / 2) * u, (y + lw / 2) * u], fill=255)

    # Tilt it, as if knocking down to the left; then fit it, centred.
    m = m.rotate(14, resample=Image.BICUBIC, center=(n / 2, n / 2))
    m = m.crop(m.getbbox())
    k = size * SS / max(m.size)
    m = m.resize((max(1, round(m.width * k)), max(1, round(m.height * k))), Image.LANCZOS)
    sq = Image.new("L", (size * SS, size * SS), 0)
    sq.paste(m, ((sq.width - m.width) // 2, (sq.height - m.height) // 2))
    return sq.resize((size, size), Image.LANCZOS)


def icon(colour, code, size):
    n = size * SS
    tile = Image.new("L", (n, n), 0)
    k = n / S
    ImageDraw.Draw(tile).rounded_rectangle(
        [TILE_INSET * k, TILE_INSET * k, n - TILE_INSET * k, n - TILE_INSET * k],
        radius=TILE_RADIUS * k, fill=255)
    tile = tile.resize((size, size), Image.LANCZOS)
    out = Image.new("RGBA", (size, size), colour + (0,))
    out.putalpha(tile)

    white = Image.new("RGBA", (size, size), (255, 255, 255, 255))
    if code and size > SMALL:
        ms = int(size * 0.56)
        mark = mark_mask(ms)
        layer = Image.new("L", (size, size), 0)
        layer.paste(mark, ((size - ms) // 2, int(size * 0.13)))
        out.paste(white, (0, 0), layer)
        big = Image.new("L", (n, n), 0)
        f = ImageFont.truetype(str(FONT), int(n * 0.17))
        dd = ImageDraw.Draw(big)
        b = dd.textbbox((0, 0), code, font=f)
        dd.text((n / 2 - (b[0] + b[2]) / 2, n * 0.755 - (b[1] + b[3]) / 2), code, font=f, fill=255)
        out.paste(white, (0, 0), big.resize((size, size), Image.LANCZOS))
    else:
        ms = int(size * 0.74)
        mark = mark_mask(ms, lines=size > 24)  # at 16 and 24 px the lines are only noise
        layer = Image.new("L", (size, size), 0)
        layer.paste(mark, ((size - ms) // 2, (size - ms) // 2))
        out.paste(white, (0, 0), layer)
    return out


def main():
    if FONT is None:
        raise SystemExit("NotoSansKR-Bold.otf를 찾지 못했습니다: ttukttak-doc을 옆에 두거나 third_party/fonts에 넣어 주세요.")
    brand = ROOT / "assets" / "brand"
    brand.mkdir(parents=True, exist_ok=True)
    for name, (colour, code) in PROGRAMS.items():
        icon(colour, code, 1024).save(brand / f"{name}.png", optimize=True)
        imgs = [icon(colour, code, s) for s in ICO_SIZES]
        imgs[-1].save(brand / f"{name}.ico", sizes=[(s, s) for s in ICO_SIZES], append_images=imgs[:-1])
    colour, code = PROGRAMS[THIS_PROGRAM]
    icon(colour, code, 256).save(ROOT / "assets" / "icon.png", optimize=True)
    imgs = [icon(colour, code, s) for s in ICO_SIZES]
    imgs[-1].save(ROOT / "assets" / "icon.ico", sizes=[(s, s) for s in ICO_SIZES], append_images=imgs[:-1])
    print("wrote assets/icon.png, assets/icon.ico, assets/brand/")

    # Microsoft Store (MSIX) logos. Each is drawn at its own size, so the
    # small ones get the small-size icon; on the wide tile the icon sits in
    # the middle of a transparent strip.
    msix = ROOT / "assets" / "msix"
    msix.mkdir(exist_ok=True)

    def logo(name, w, h=None):
        h = h or w
        side = min(w, h)
        canvas = Image.new("RGBA", (w, h), (0, 0, 0, 0))
        canvas.paste(icon(colour, code, side), ((w - side) // 2, (h - side) // 2))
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


if __name__ == "__main__":
    main()
