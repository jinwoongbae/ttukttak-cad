//! Proxy graphics: the picture a program's own objects leave in a drawing
//! for programs that do not know them (Civil 3D, Plant 3D, MEP and other
//! add-ons; ACAD_PROXY_ENTITY). A list of drawing commands: lines,
//! circles, arcs, text, faces, with colour and layer changes between them.
//! Format as in the ODA's DWG notes; ezdxf's reader was the guide.

use crate::doc::{Color, EntColor, Entity, Geom, MeshFace, PolyVertex, Rgb, Text, TextStyle, ocs_axes};
use glam::{DMat4, DVec2, DVec3};

/// What a command list draws, in the entity's own place (WCS).
pub struct Drawn {
    pub ents: Vec<Entity>,
}

/// The drawing's layers in table order (proxy graphics name layers by
/// their position) and a style to set text in.
pub struct Context<'a> {
    pub layers: &'a [usize],
    pub style: &'a TextStyle,
}

struct Bytes<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i + n)?;
        self.i += n;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn v3(&mut self) -> Option<DVec3> {
        Some(DVec3::new(self.f64()?, self.f64()?, self.f64()?))
    }
    /// NUL-terminated, padded to 4 bytes.
    fn string(&mut self) -> Option<String> {
        let rest = self.b.get(self.i..)?;
        let n = rest.iter().position(|&c| c == 0)?;
        let (text, _, _) = encoding_rs::EUC_KR.decode(&rest[..n]);
        self.i += (n + 1).div_ceil(4) * 4;
        Some(text.into_owned())
    }
    /// UTF-16, two NULs at the end, padded to 4 bytes.
    fn wstring(&mut self) -> Option<String> {
        let rest = self.b.get(self.i..)?;
        let mut units = Vec::new();
        let mut k = 0;
        loop {
            let u = u16::from_le_bytes([*rest.get(k)?, *rest.get(k + 1)?]);
            k += 2;
            if u == 0 {
                break;
            }
            units.push(u);
        }
        self.i += k.div_ceil(4) * 4;
        Some(String::from_utf16_lossy(&units))
    }
}

/// DWG's bit-packed values, most significant bit first.
struct Bits<'a> {
    b: &'a [u8],
    bit: usize,
}

impl Bits<'_> {
    fn bits(&mut self, n: u32) -> Option<u64> {
        let mut v = 0u64;
        for _ in 0..n {
            let byte = *self.b.get(self.bit >> 3)?;
            v = (v << 1) | ((byte >> (7 - (self.bit & 7))) & 1) as u64;
            self.bit += 1;
        }
        Some(v)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.bits(8)? as u8)
    }
    fn raw<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut out = [0u8; N];
        for o in &mut out {
            *o = self.byte()?;
        }
        Some(out)
    }
    fn raw_long(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.raw::<4>()?))
    }
    fn raw_double(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.raw::<8>()?))
    }
    fn bit_short(&mut self) -> Option<i64> {
        Some(match self.bits(2)? {
            0 => i16::from_le_bytes(self.raw::<2>()?) as i64,
            1 => self.byte()? as i64,
            2 => 0,
            _ => 256,
        })
    }
    fn bit_long(&mut self) -> Option<i64> {
        Some(match self.bits(2)? {
            0 => self.raw_long()? as i32 as i64,
            1 => self.byte()? as i64,
            _ => 0,
        })
    }
    fn bit_double(&mut self) -> Option<f64> {
        Some(match self.bits(2)? {
            0 => self.raw_double()?,
            1 => 1.0,
            _ => 0.0,
        })
    }
    /// A double that changes only some bytes of the one before it.
    fn bit_double_default(&mut self, default: f64) -> Option<f64> {
        let mut d = default.to_le_bytes();
        Some(match self.bits(2)? {
            0 => default,
            1 => {
                for k in d.iter_mut().take(4) {
                    *k = self.byte()?;
                }
                f64::from_le_bytes(d)
            }
            2 => {
                d[4] = self.byte()?;
                d[5] = self.byte()?;
                for k in d.iter_mut().take(4) {
                    *k = self.byte()?;
                }
                f64::from_le_bytes(d)
            }
            _ => self.raw_double()?,
        })
    }
}

struct State {
    color: EntColor,
    layer: usize,
    fill: bool,
    matrices: Vec<DMat4>,
}

/// Reads a command list. Unknown commands are skipped; `None` only if the
/// data is not proxy graphics at all.
pub fn read(data: &[u8], cx: &Context) -> Option<Drawn> {
    let mut b = Bytes { b: data, i: 0 };
    let size = b.u32()? as usize;
    let _count = b.u32()?;
    if size > data.len() || size < 8 {
        return None;
    }
    let mut st = State { color: EntColor::ByBlock, layer: 0, fill: false, matrices: Vec::new() };
    let mut ents = Vec::new();
    let mut at = 8;
    while at + 8 <= size {
        let len = u32::from_le_bytes(data[at..at + 4].try_into().ok()?) as usize;
        let kind = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?);
        if len < 8 || at + len > data.len() {
            break;
        }
        let body = &data[at + 8..at + len];
        at += len;
        let before = ents.len();
        // A broken command is skipped; the rest may still draw.
        let _ = command(kind, body, cx, &mut st, &mut ents);
        if ents.len() > before {
            st.fill = false;
        }
    }
    Some(Drawn { ents })
}

fn command(kind: u32, body: &[u8], cx: &Context, st: &mut State, out: &mut Vec<Entity>) -> Option<()> {
    let mut b = Bytes { b: body, i: 0 };
    let mut drawn: Option<Geom> = None;
    let mut push = |g: Geom| drawn = Some(g);
    match kind {
        // Extents.
        1 => {}
        2 => {
            let center = b.v3()?;
            let radius = b.f64()?;
            let normal = b.v3()?.normalize_or(DVec3::Z);
            push(Geom::Circle { center, radius, normal });
        }
        3 => {
            let (p1, p2, p3) = (b.v3()?, b.v3()?, b.v3()?);
            let (center, radius, normal) = circle_3p(p1, p2, p3)?;
            push(Geom::Circle { center, radius, normal });
        }
        4 => {
            let center = b.v3()?;
            let radius = b.f64()?;
            let normal = b.v3()?.normalize_or(DVec3::Z);
            let start_vec = b.v3()?;
            let sweep = b.f64()?;
            let (ax, ay) = ocs_axes(normal);
            let a0 = start_vec.dot(ay).atan2(start_vec.dot(ax));
            let (start, end) = if sweep >= 0.0 { (a0, a0 + sweep) } else { (a0 + sweep, a0) };
            push(Geom::Arc { center, radius, start, end, normal });
        }
        5 => {
            let (p1, p2, p3) = (b.v3()?, b.v3()?, b.v3()?);
            let (center, radius, normal) = circle_3p(p1, p2, p3)?;
            let (ax, ay) = ocs_axes(normal);
            let ang = |p: DVec3| (p - center).dot(ay).atan2((p - center).dot(ax));
            // The normal makes p1 → p2 → p3 run counter-clockwise.
            push(Geom::Arc { center, radius, start: ang(p1), end: ang(p3), normal });
        }
        6 | 32 => {
            let mut n = b.u32()? as usize;
            if kind == 32 {
                n += 1;
            }
            let mut pts: Vec<DVec3> = (0..n.min(1 << 20)).map(|_| b.v3()).collect::<Option<_>>()?;
            let normal = if kind == 32 { pts.pop()?.normalize_or(DVec3::Z) } else { plane_normal(&pts) };
            push(polyline(&pts, normal, false));
        }
        7 => {
            let n = b.u32()? as usize;
            let pts: Vec<DVec3> = (0..n.min(1 << 20)).map(|_| b.v3()).collect::<Option<_>>()?;
            let normal = plane_normal(&pts);
            if st.fill && pts.len() >= 3 {
                push(Geom::Hatch(Box::new(crate::hatch::new_hatch(vec![pts], normal, "SOLID", 1.0, 0.0))));
            } else {
                push(polyline(&pts, normal, true));
            }
        }
        8 => {
            let (rows, cols) = (b.u32()? as usize, b.u32()? as usize);
            if rows < 2 || cols < 2 || rows * cols > 1 << 22 {
                return None;
            }
            let v: Vec<DVec3> = (0..rows * cols).map(|_| b.v3()).collect::<Option<_>>()?;
            let mut faces = Vec::new();
            for r in 0..rows - 1 {
                for c in 0..cols - 1 {
                    let k = |r: usize, c: usize| v[r * cols + c];
                    faces.push(MeshFace { pts: [k(r, c), k(r, c + 1), k(r + 1, c + 1), k(r + 1, c)], hidden: 0 });
                }
            }
            push(Geom::Mesh(faces));
        }
        9 => {
            let n = b.u32()? as usize;
            let v: Vec<DVec3> = (0..n.min(1 << 22)).map(|_| b.v3()).collect::<Option<_>>()?;
            let entries = b.u32()? as usize;
            let mut read = 0;
            let mut faces = Vec::new();
            while read < entries {
                let k = b.i32()?.unsigned_abs() as usize;
                read += 1 + k;
                let idx: Vec<usize> = (0..k).map(|_| b.u32().map(|i| i as usize)).collect::<Option<_>>()?;
                let p: Vec<DVec3> = idx.iter().filter_map(|&i| v.get(i).copied()).collect();
                if p.len() != k || k < 3 {
                    continue;
                }
                if k == 4 {
                    faces.push(MeshFace { pts: [p[0], p[1], p[2], p[3]], hidden: 0 });
                } else {
                    for j in 1..k - 1 {
                        let mut hidden = 0;
                        if j > 1 {
                            hidden |= 1;
                        }
                        if j < k - 2 {
                            hidden |= 4 | 8;
                        }
                        faces.push(MeshFace { pts: [p[0], p[j], p[j + 1], p[j + 1]], hidden });
                    }
                }
            }
            if !faces.is_empty() {
                push(Geom::Mesh(faces));
            }
        }
        10 | 36 => {
            let (pos, normal, dir) = (b.v3()?, b.v3()?, b.v3()?);
            let (height, width, oblique) = (b.f64()?, b.f64()?, b.f64()?);
            let text = if kind == 36 { b.wstring()? } else { b.string()? };
            push(text_geom(cx.style, text, pos, normal, dir, height, width, oblique, None));
        }
        11 | 38 => {
            let (pos, normal, dir) = (b.v3()?, b.v3()?, b.v3()?);
            let text = if kind == 38 { b.wstring()? } else { b.string()? };
            let _len_raw = (b.i32()?, b.i32()?);
            let (height, width, oblique, _tracking) = (b.f64()?, b.f64()?, b.f64()?, b.f64()?);
            let flags: Vec<u32> = (0..5).map(|_| b.u32()).collect::<Option<_>>()?;
            let font = if kind == 38 {
                let _bold_italic_charset_pitch = (b.u32()?, b.u32()?, b.u32()?, b.u32()?);
                let _typeface = b.wstring()?;
                (b.wstring()?, b.wstring().unwrap_or_default())
            } else {
                (b.string()?, b.string().unwrap_or_default())
            };
            let mut g = text_geom(cx.style, text, pos, normal, dir, height, width, oblique, Some(font));
            if let Geom::Text(t) = &mut g {
                t.flags = (flags[0] as u8 & 1) * 2 + (flags[1] as u8 & 1) * 4;
            }
            push(g);
        }
        12 | 13 => {
            let (a, p) = (b.v3()?, b.v3()?);
            let dir = (p - a).normalize_or_zero();
            if dir != DVec3::ZERO {
                push(Geom::XLine { base: a, dir, ray: kind == 13 });
            }
        }
        14 => {
            st.color = match b.u32()? {
                0 => EntColor::ByBlock,
                c @ 1..=255 => EntColor::Color(Color::Aci(c as u8)),
                _ => EntColor::ByLayer,
            };
        }
        16 => {
            let k = b.u32()? as usize;
            st.layer = cx.layers.get(k).copied().unwrap_or(0);
        }
        20 => st.fill = b.u32()? != 0,
        22 => {
            let v = b.u32()?;
            st.color = match v >> 24 {
                0xC0 => EntColor::ByLayer,
                0xC1 => EntColor::ByBlock,
                0xC2 => EntColor::Color(Color::Rgb(Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))),
                0xC3 => match v & 0xFF {
                    0 => EntColor::ByBlock,
                    c @ 1..=255 => EntColor::Color(Color::Aci(c as u8)),
                    _ => EntColor::ByLayer,
                },
                _ => st.color,
            };
        }
        29 | 30 => {
            let v: Vec<f64> = (0..16).map(|_| b.f64()).collect::<Option<_>>()?;
            // Row by row; points are columns.
            let mat = DMat4::from_cols_array(&v.try_into().ok()?).transpose();
            let top = st.matrices.last().copied().unwrap_or(DMat4::IDENTITY);
            st.matrices.push(top * mat);
        }
        31 => {
            st.matrices.pop();
        }
        33 => {
            if let Some(g) = lwpolyline(body) {
                push(g);
            }
        }
        44 => {
            let center = b.v3()?;
            let normal = b.v3()?.normalize_or(DVec3::Z);
            let (major_len, minor_len) = (b.f64()?, b.f64()?);
            let (start, end, angle) = (b.f64()?, b.f64()?, b.f64()?);
            if major_len <= 0.0 {
                return None;
            }
            let (ax, ay) = ocs_axes(normal);
            let major = (ax * angle.cos() + ay * angle.sin()) * major_len;
            push(Geom::Ellipse(Box::new(crate::doc::Ellipse { center, major, ratio: minor_len / major_len, start, end, normal })));
        }
        _ => {}
    }
    if let Some(g) = drawn {
        let m = st.matrices.last().copied().unwrap_or(DMat4::IDENTITY);
        let g = if m == DMat4::IDENTITY { g } else { crate::geom::transform(&g, &m) };
        out.push(Entity::new(st.layer, st.color, g));
    }
    Some(())
}

/// The normal of the plane points lie in (Z for flat drawings).
fn plane_normal(pts: &[DVec3]) -> DVec3 {
    if pts.iter().all(|p| (p.z - pts[0].z).abs() < 1e-9) {
        return DVec3::Z;
    }
    let mut n = DVec3::ZERO;
    for w in pts.windows(3) {
        n += (w[1] - w[0]).cross(w[2] - w[1]);
    }
    n.normalize_or(DVec3::Z)
}

fn polyline(pts: &[DVec3], normal: DVec3, closed: bool) -> Geom {
    if pts.len() == 1 || (pts.len() == 2 && pts[0].distance(pts[1]) < 1e-12) {
        return Geom::Point(pts[0]);
    }
    Geom::Polyline { verts: pts.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal, closed }
}

fn circle_3p(p1: DVec3, p2: DVec3, p3: DVec3) -> Option<(DVec3, f64, DVec3)> {
    let (a, b) = (p2 - p1, p3 - p1);
    let n = a.cross(b);
    if n.length_squared() < 1e-24 {
        return None;
    }
    let center = p1 + (b.cross(n) * a.length_squared() + n.cross(a) * b.length_squared()) / (2.0 * n.length_squared());
    Some((center, center.distance(p1), n.normalize()))
}

#[allow(clippy::too_many_arguments)]
fn text_geom(style: &TextStyle, text: String, pos: DVec3, normal: DVec3, dir: DVec3, height: f64, width: f64, oblique: f64, font: Option<(String, String)>) -> Geom {
    let normal = normal.normalize_or(DVec3::Z);
    let mut st = style.clone();
    if let Some((f, big)) = font.filter(|(f, _)| !f.is_empty()) {
        st.font = f;
        st.bigfont = big;
    }
    let mut t = Text::new(text, pos, height, &st);
    t.normal = normal;
    let (ax, ay) = ocs_axes(normal);
    t.rotation = dir.dot(ay).atan2(dir.dot(ax));
    t.width = if width > 0.0 { width } else { 1.0 };
    t.oblique = oblique;
    Geom::Text(Box::new(t))
}

/// A light polyline in DWG's own bit-packed form.
fn lwpolyline(data: &[u8]) -> Option<Geom> {
    let mut s = Bits { b: data, bit: 0 };
    let _bytes = s.raw_long()?;
    let flag = s.bit_short()?;
    if flag & 4 != 0 {
        s.bit_double()?;
    }
    let elevation = if flag & 8 != 0 { s.bit_double()? } else { 0.0 };
    if flag & 2 != 0 {
        s.bit_double()?;
    }
    let normal = if flag & 1 != 0 { DVec3::new(s.bit_double()?, s.bit_double()?, s.bit_double()?).normalize_or(DVec3::Z) } else { DVec3::Z };
    let closed = flag & 512 != 0;
    let count = s.bit_long()?.clamp(0, 1 << 20) as usize;
    if count == 0 {
        return None;
    }
    let bulges = if flag & 16 != 0 { s.bit_long()?.max(0) as usize } else { 0 };
    // R2010 and later: vertex ids and widths counts (the drawings this
    // program reads are all that new or converted to it).
    let ids = if flag & 1024 != 0 { s.bit_long()?.max(0) as usize } else { 0 };
    let widths = if flag & 32 != 0 { s.bit_long()?.max(0) as usize } else { 0 };
    let mut pts = vec![DVec2::new(s.raw_double()?, s.raw_double()?)];
    for _ in 1..count {
        let prev = *pts.last()?;
        pts.push(DVec2::new(s.bit_double_default(prev.x)?, s.bit_double_default(prev.y)?));
    }
    let b: Vec<f64> = (0..bulges).map(|_| s.bit_double()).collect::<Option<_>>()?;
    for _ in 0..ids {
        s.bit_long()?;
    }
    for _ in 0..widths {
        s.bit_double()?;
        s.bit_double()?;
    }
    let (ax, ay) = ocs_axes(normal);
    let verts = pts.iter().enumerate().map(|(k, p)| PolyVertex { pos: ax * p.x + ay * p.y + normal * elevation, bulge: b.get(k).copied().unwrap_or(0.0) }).collect();
    Some(Geom::Polyline { verts, normal, closed })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a command list.
    pub(crate) struct Writer(Vec<u8>, u32);

    impl Writer {
        pub(crate) fn new() -> Self {
            Writer(vec![0; 8], 0)
        }
        pub(crate) fn cmd(&mut self, kind: u32, body: &[u8]) -> &mut Self {
            let mut b = body.to_vec();
            while b.len() % 4 != 0 {
                b.push(0);
            }
            self.0.extend(((b.len() + 8) as u32).to_le_bytes());
            self.0.extend(kind.to_le_bytes());
            self.0.extend(b);
            self.1 += 1;
            self
        }
        pub(crate) fn done(&mut self) -> Vec<u8> {
            let n = self.0.len() as u32;
            self.0[..4].copy_from_slice(&n.to_le_bytes());
            self.0[4..8].copy_from_slice(&self.1.to_le_bytes());
            self.0.clone()
        }
    }

    pub(crate) fn f(v: &[f64]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_le_bytes()).collect()
    }

    #[test]
    fn draws_lines_circles_text_and_fills() {
        let mut poly = 3u32.to_le_bytes().to_vec();
        poly.extend(f(&[0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 10.0, 5.0, 0.0]));
        let mut circle = f(&[5.0, 5.0, 0.0, 2.0]);
        circle.extend(f(&[0.0, 0.0, 1.0]));
        let mut text = f(&[1.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0, 2.5, 1.0, 0.0]);
        text.extend("측점\0".encode_utf16().flat_map(|u| u.to_le_bytes()));
        let mut tri = 3u32.to_le_bytes().to_vec();
        tri.extend(f(&[0.0, 0.0, 0.0, 4.0, 0.0, 0.0, 0.0, 4.0, 0.0]));
        // Arc: centre origin, radius 3, from +X a quarter turn.
        let mut arc = f(&[0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, std::f64::consts::FRAC_PI_2]);
        arc.extend(0u32.to_le_bytes());
        // A translation by (100, 0, 0), row by row.
        let mat = f(&[1.0, 0.0, 0.0, 100.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]);
        let data = Writer::new()
            .cmd(6, &poly)
            .cmd(14, &1u32.to_le_bytes())
            .cmd(2, &circle)
            .cmd(36, &text)
            .cmd(20, &1u32.to_le_bytes())
            .cmd(7, &tri)
            .cmd(29, &mat)
            .cmd(4, &arc)
            .cmd(31, &[])
            .cmd(999, &[1, 2, 3, 4])
            .done();
        let st = TextStyle::default();
        let d = read(&data, &Context { layers: &[0], style: &st }).unwrap();
        let kinds: Vec<&str> = d.ents.iter().map(|e| e.geom.kind_name()).collect();
        assert_eq!(d.ents.len(), 5, "{kinds:?}");
        assert!(matches!(&d.ents[0].geom, Geom::Polyline { verts, .. } if verts.len() == 3));
        assert_eq!(d.ents[0].color, EntColor::ByBlock);
        assert!(matches!(d.ents[1].geom, Geom::Circle { radius, .. } if radius == 2.0));
        assert_eq!(d.ents[1].color, EntColor::Color(Color::Aci(1)));
        let Geom::Text(t) = &d.ents[2].geom else { panic!() };
        assert_eq!(t.text, "측점");
        assert!((t.rotation - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        assert!(matches!(d.ents[3].geom, Geom::Hatch(_)));
        let Geom::Arc { center, start, end, .. } = d.ents[4].geom else { panic!() };
        assert!(center.distance(DVec3::new(100.0, 0.0, 0.0)) < 1e-9);
        assert!(start.abs() < 1e-9 && (end - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
    }

    #[test]
    fn reads_bit_packed_light_polylines() {
        // Two points (0,0) and (3,4), closed (flag 512), no bulges: built bit by bit.
        let mut bits: Vec<u8> = Vec::new();
        let mut push = |v: u64, n: u32| {
            for k in (0..n).rev() {
                bits.push(((v >> k) & 1) as u8);
            }
        };
        let raw = |push: &mut dyn FnMut(u64, u32), bytes: &[u8]| {
            for b in bytes {
                push(*b as u64, 8);
            }
        };
        raw(&mut push, &0u32.to_le_bytes());
        // Bit short 512: code 00 then 16 raw bits.
        push(0, 2);
        raw(&mut push, &512i16.to_le_bytes());
        // Bit long 2: code 01 then a byte.
        push(1, 2);
        push(2, 8);
        raw(&mut push, &0f64.to_le_bytes());
        raw(&mut push, &0f64.to_le_bytes());
        // x: full double (code 11), y: full double.
        push(3, 2);
        raw(&mut push, &3f64.to_le_bytes());
        push(3, 2);
        raw(&mut push, &4f64.to_le_bytes());
        let bytes: Vec<u8> = bits.chunks(8).map(|c| c.iter().enumerate().fold(0u8, |a, (i, b)| a | (b << (7 - i)))).collect();
        let Some(Geom::Polyline { verts, closed, .. }) = lwpolyline(&bytes) else { panic!() };
        assert!(closed);
        assert_eq!(verts.iter().map(|v| v.pos).collect::<Vec<_>>(), [DVec3::ZERO, DVec3::new(3.0, 4.0, 0.0)]);
    }
}
