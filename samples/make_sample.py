"""Writes samples/sample.dxf: a small floor plan with blocks plus 3D faces.

Encoded in CP949 with $DWGCODEPAGE ANSI_949, like older Korean drawings.
Run: python samples/make_sample.py
"""
import math, pathlib

out = []
def g(code, value): out.extend([str(code), str(value)])

def ent(kind, layer, **codes):
    g(0, kind); g(8, layer)
    for k, v in codes.items():
        g(int(k[1:]), v)

def line(layer, a, b, color=None):
    g(0, "LINE"); g(8, layer)
    if color is not None: g(62, color)
    for i, v in enumerate(a): g(10 + i * 10, v)
    for i, v in enumerate(b): g(11 + i * 10, v)

def lwpoly(layer, pts, closed=False, bulges=None):
    g(0, "LWPOLYLINE"); g(8, layer); g(90, len(pts)); g(70, 1 if closed else 0)
    for i, (x, y) in enumerate(pts):
        g(10, x); g(20, y)
        if bulges and bulges[i]: g(42, bulges[i])

def face(layer, p, color=None):
    g(0, "3DFACE"); g(8, layer)
    if color is not None: g(62, color)
    for k, pt in enumerate(p):
        for i, v in enumerate(pt): g(10 + k + i * 10, v)

g(0, "SECTION"); g(2, "HEADER"); g(9, "$DWGCODEPAGE"); g(3, "ANSI_949"); g(9, "$LTSCALE"); g(40, 20); g(0, "ENDSEC")

g(0, "SECTION"); g(2, "TABLES")
g(0, "TABLE"); g(2, "STYLE"); g(70, 2)
g(0, "STYLE"); g(2, "STANDARD"); g(70, 0); g(40, 0); g(41, 1); g(50, 0); g(3, "romans.shx"); g(4, "whgtxt.shx")
g(0, "STYLE"); g(2, "제목"); g(70, 0); g(40, 0); g(41, 0.9); g(50, 0); g(3, "malgunbd.ttf"); g(4, "")
g(0, "ENDTAB")
# Linetypes: chain line for grid axes, short dashes for hidden edges.
g(0, "TABLE"); g(2, "LTYPE"); g(70, 3)
g(0, "LTYPE"); g(2, "CONTINUOUS"); g(70, 0); g(3, "Solid line"); g(72, 65); g(73, 0); g(40, 0)
g(0, "LTYPE"); g(2, "CENTER"); g(70, 0); g(3, "중심선 ____ _ ____"); g(72, 65); g(73, 4); g(40, 50)
for d in (32, -6, 6, -6): g(49, d)
g(0, "LTYPE"); g(2, "HIDDEN"); g(70, 0); g(3, "숨은선 _ _ _"); g(72, 65); g(73, 2); g(40, 9)
for d in (6, -3): g(49, d)
g(0, "ENDTAB")
g(0, "TABLE"); g(2, "LAYER")
for name, color in [("0", 7), ("벽체", 1), ("문", 3), ("기둥", 5), ("가구", 4), ("치수", 2), ("숨김", 6), ("중심선", 1)]:
    g(0, "LAYER"); g(2, name); g(70, 0); g(62, -color if name == "숨김" else color)
    g(6, "CENTER" if name == "중심선" else "CONTINUOUS")
g(0, "ENDTAB"); g(0, "ENDSEC")

# Door block: 900 leaf + swing arc, drawn on layer 0 so it takes the insert's layer.
g(0, "SECTION"); g(2, "BLOCKS")
g(0, "BLOCK"); g(8, "0"); g(2, "문900"); g(70, 0); g(10, 0); g(20, 0); g(30, 0)
line("0", (0, 0, 0), (0, 900, 0))
g(0, "ARC"); g(8, "0"); g(10, 0); g(20, 0); g(30, 0); g(40, 900); g(50, 0); g(51, 90)
g(0, "ENDBLK")
# Title block with attributes.
g(0, "BLOCK"); g(8, "0"); g(2, "표제"); g(70, 2); g(10, 0); g(20, 0); g(30, 0)
for a, b in [((0, 0), (3000, 0)), ((3000, 0), (3000, 800)), ((3000, 800), (0, 800)), ((0, 800), (0, 0)), ((0, 400), (3000, 400))]:
    g(0, "LINE"); g(8, "0"); g(10, a[0]); g(20, a[1]); g(30, 0); g(11, b[0]); g(21, b[1]); g(31, 0)
g(0, "ATTDEF"); g(8, "0"); g(10, 100); g(20, 500); g(30, 0); g(40, 180); g(1, ""); g(3, "도면명"); g(2, "TITLE"); g(70, 0)
g(0, "ENDBLK")
g(0, "ENDSEC")

g(0, "SECTION"); g(2, "ENTITIES")
W, H = 10000, 8000
lwpoly("벽체", [(0, 0), (W, 0), (W, H), (0, H)], closed=True)
lwpoly("벽체", [(200, 200), (W - 200, 200), (W - 200, H - 200), (200, H - 200)], closed=True)
line("벽체", (6000, 200, 0), (6000, 3000, 0))
line("벽체", (6000, 3900, 0), (6000, H - 200, 0))
# Doors: normal, rotated, mirrored.
for x, y, rot, sx in [(6000, 3000, 0, 1), (2000, 200, 90, 1), (8000, 200, 90, -1)]:
    g(0, "INSERT"); g(8, "문"); g(2, "문900"); g(10, x); g(20, y); g(30, 0); g(41, sx); g(42, 1); g(43, 1); g(50, rot)
# Columns.
for x in (0, W / 2, W):
    for y in (0, H):
        g(0, "CIRCLE"); g(8, "기둥"); g(10, x); g(20, y); g(30, 0); g(40, 300)
# Grid axes through the columns, on the chain-line layer.
for x in (0, W / 2, W):
    line("중심선", (x, -800, 0), (x, H + 800, 0))
for y in (0, H):
    line("중심선", (-800, y, 0), (W + 800, y, 0))
# Cabinet outline seen from above: hidden edges, linetype set per entity.
g(0, "LWPOLYLINE"); g(8, "가구"); g(6, "HIDDEN"); g(48, 0.5); g(90, 4); g(70, 1)
for x, y in [(7300, 6000), (8900, 6000), (8900, 7000), (7300, 7000)]: g(10, x); g(20, y)
# Rounded table outline with bulges (semicircle ends).
lwpoly("가구", [(2000, 5000), (4000, 5000), (4000, 6000), (2000, 6000)], closed=True, bulges=[0, 1, 0, 1])
# Hidden layer: must not render.
line("숨김", (0, 0, 0), (W, H, 0))
# 3D box (cabinet) on the 가구 layer: 1200 x 600 x 2000.
x0, y0, z0, dx, dy, dz = 7500, 6200, 0, 1200, 600, 2000
c = [(x0 + (i & 1) * dx, y0 + ((i >> 1) & 1) * dy, z0 + ((i >> 2) & 1) * dz) for i in range(8)]
for q in [(0, 1, 3, 2), (4, 5, 7, 6), (0, 1, 5, 4), (2, 3, 7, 6), (0, 2, 6, 4), (1, 3, 7, 5)]:
    face("가구", [c[k] for k in q])
# 3D helix as an old-style 3D polyline (stair handrail).
g(0, "POLYLINE"); g(8, "치수"); g(66, 1); g(10, 0); g(20, 0); g(30, 0); g(70, 8)
for i in range(121):
    t = i / 120 * 4 * math.pi
    g(0, "VERTEX"); g(8, "치수"); g(10, 3000 + 800 * math.cos(t)); g(20, 2500 + 800 * math.sin(t)); g(30, i * 25); g(70, 32)
g(0, "SEQEND"); g(8, "치수")
g(0, "TEXT"); g(8, "치수"); g(10, 500); g(20, 500); g(40, 250); g(1, "거실")
# Centred, rotated text with control codes.
g(0, "TEXT"); g(8, "치수"); g(10, 0); g(20, 0); g(30, 0); g(40, 150); g(1, "기둥 %%c300 (H=2400)"); g(50, 90); g(72, 1); g(73, 2); g(11, 9500); g(21, 3500); g(31, 0)
# Multi-line text with formatting and word wrap.
g(0, "MTEXT"); g(8, "치수"); g(10, 5200); g(20, 7700); g(30, 0); g(40, 160); g(41, 2600); g(71, 1); g(7, "STANDARD")
g(1, "{\\fArial|b1;주의사항}\\P1. 모든 치수는 mm 단위이며 현장 확인 후 시공한다. 2. 마감 높이 EL+0 기준")
# Aligned text between two points.
g(0, "TEXT"); g(8, "문"); g(10, 2000); g(20, 6100); g(30, 0); g(40, 200); g(1, "식탁 2000"); g(72, 3); g(11, 4000); g(21, 6100); g(31, 0); g(7, "제목")
# Title block insert with an attribute value.
g(0, "INSERT"); g(8, "0"); g(66, 1); g(2, "표제"); g(10, 6800); g(20, -2200); g(30, 0)
g(0, "ATTRIB"); g(8, "0"); g(10, 6900); g(20, -1700); g(30, 0); g(40, 180); g(1, "1층 평면도 (S=1/100)"); g(2, "TITLE"); g(70, 0); g(7, "제목")
g(0, "SEQEND"); g(8, "0")
# Ellipse (mirror) and a spline (handrail curve).
g(0, "ELLIPSE"); g(8, "가구"); g(10, 8100); g(20, 4300); g(30, 0); g(11, 700); g(21, 0); g(31, 0); g(40, 0.45); g(41, 0); g(42, 6.283185307179586)
g(0, "SPLINE"); g(8, "치수"); g(70, 8); g(71, 3); g(72, 10); g(73, 6); g(74, 0)
for k in [0, 0, 0, 0, 1, 2, 3, 3, 3, 3]:
    g(40, k)
for x, y in [(5200, 2500), (5700, 3400), (6300, 1800), (6900, 3300), (7400, 2000), (7700, 2800)]:
    g(10, x); g(20, y); g(30, 0)
# Hatch with a pattern: the rounded table, polyline boundary with bulges.
g(0, "HATCH"); g(8, "가구"); g(10, 0); g(20, 0); g(30, 0); g(210, 0); g(220, 0); g(230, 1); g(2, "ANSI31"); g(70, 0); g(71, 0)
g(91, 1); g(92, 3); g(72, 1); g(73, 1); g(93, 4)
for (x, y), b in zip([(2000, 5000), (4000, 5000), (4000, 6000), (2000, 6000)], [0, 1, 0, 1]):
    g(10, x); g(20, y); g(42, b)
g(97, 0); g(75, 0); g(76, 1); g(52, 0); g(41, 20); g(77, 0); g(78, 1)
g(53, 45); g(43, 0); g(44, 0); g(45, -44.9013); g(46, 44.9013); g(79, 0)
g(98, 0)
# Solid hatch, edge boundary: three lines and an arc (a "D").
g(0, "HATCH"); g(8, "벽체"); g(62, 8); g(10, 0); g(20, 0); g(30, 0); g(210, 0); g(220, 0); g(230, 1); g(2, "SOLID"); g(70, 1); g(71, 0)
g(91, 1); g(92, 1); g(93, 4)
g(72, 1); g(10, 5000); g(20, 500); g(11, 6000); g(21, 500)
g(72, 2); g(10, 6000); g(20, 1000); g(40, 500); g(50, 270); g(51, 90); g(73, 1)
g(72, 1); g(10, 6000); g(20, 1500); g(11, 5000); g(21, 1500)
g(72, 1); g(10, 5000); g(20, 1500); g(11, 5000); g(21, 500)
g(97, 0); g(75, 0); g(76, 1); g(98, 0)
g(0, "ENDSEC"); g(0, "EOF")

p = pathlib.Path(__file__).with_name("sample.dxf")
p.write_bytes(("\r\n".join(out) + "\r\n").encode("cp949"))
print("wrote", p)
