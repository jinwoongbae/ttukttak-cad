//! ACIS solids (DXF/DWG 3DSOLID, REGION, BODY).
//!
//! AutoCAD keeps solids as ACIS data: text (SAT) in older files, binary
//! (SAB) from AutoCAD 2013 on. Both read here into the same records, then
//! each face turns into triangles: planes, cylinders and cones, spheres
//! and tori exactly, other surfaces flattened onto their boundary. Faces
//! share their boundary points, so a solid comes out closed and can take
//! part in booleans.
//!
//! Writing goes the other way only for solids made of flat faces (what
//! booleans make here): one ACIS face per flat patch.

use glam::{DMat3, DMat4, DVec2, DVec3};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// The solid as triangles and edges, in drawing coordinates.
#[derive(Clone, Debug, Default)]
pub struct Tess {
    pub pos: Vec<DVec3>,
    /// Normal at each position (faces keep their own positions).
    pub nrm: Vec<DVec3>,
    pub tris: Vec<[u32; 3]>,
    /// The solid's edges, for drawing.
    pub edges: Vec<Vec<DVec3>>,
    /// Every face flat: may be a faceted copy of a curved solid.
    pub planar: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Ptr(i64),
    Num(f64),
    Word(String),
    Bool(bool),
}

#[derive(Debug)]
struct Rec {
    name: String,
    toks: Vec<Tok>,
}

/// Records of a SAT text; the version comes first.
fn parse_sat(text: &str) -> Option<(u32, Vec<Rec>)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let version: u32 = lines.first()?.split_whitespace().next()?.parse().ok()?;
    // Header: version line, then (from ACIS 2) product and units lines.
    let rest: String = lines[header_len(&lines)..].join("\n");
    let chars: Vec<char> = rest.chars().collect();
    let mut recs = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut name: Option<String> = None;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' {
            if let Some(n) = name.take() {
                recs.push(Rec { name: n, toks: std::mem::take(&mut cur) });
            }
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && !chars[i].is_whitespace() && chars[i] != '#' {
            i += 1;
        }
        let t: String = chars[start..i].iter().collect();
        // "@7 unknown": a counted string.
        if let Some(n) = t.strip_prefix('@').and_then(|n| n.parse::<usize>().ok()) {
            i += 1;
            let end = (i + n).min(chars.len());
            cur.push(Tok::Word(chars[i.min(end)..end].iter().collect()));
            i = end;
            continue;
        }
        if name.is_none() {
            if t.starts_with("End-of-") {
                break;
            }
            name = Some(t);
            continue;
        }
        cur.push(if let Some(p) = t.strip_prefix('$') {
            Tok::Ptr(p.parse().unwrap_or(-1))
        } else if let Ok(v) = t.parse::<f64>() {
            Tok::Num(v)
        } else {
            Tok::Word(t)
        });
    }
    Some((version, recs))
}

/// How many lines the header takes: those starting with a number.
fn header_len<S: AsRef<str>>(lines: &[S]) -> usize {
    1 + lines[1.min(lines.len())..].iter().take(2).take_while(|l| l.as_ref().split_whitespace().next().is_some_and(|t| t.parse::<f64>().is_ok())).count()
}

/// Records of a SAB binary.
fn parse_sab(b: &[u8]) -> Option<(u32, Vec<Rec>)> {
    if b.len() < 31 || !(b.starts_with(b"ACIS BinaryFile") || b.starts_with(b"ASM BinaryFile")) {
        return None;
    }
    // "ASM BinaryFile4" and "ACIS BinaryFile" are both 15 bytes.
    let mut i = 15;
    let int = |b: &[u8], i: usize| -> Option<i32> { Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
    let dbl = |b: &[u8], i: usize| -> Option<f64> { Some(f64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?)) };
    let version = int(b, i)? as u32;
    i += 16;
    let mut recs = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut parts: Vec<String> = Vec::new();
    let mut name: Option<String> = None;
    let text = |b: &[u8], i: usize, n: usize| -> Option<String> { Some(String::from_utf8_lossy(b.get(i..i + n)?).into_owned()) };
    while i < b.len() {
        let tag = b[i];
        i += 1;
        match tag {
            0x04 => {
                cur.push(Tok::Num(int(b, i)? as f64));
                i += 4;
            }
            0x06 | 0x17 => {
                cur.push(Tok::Num(dbl(b, i)?));
                i += 8;
            }
            0x07 => {
                let n = *b.get(i)? as usize;
                cur.push(Tok::Word(text(b, i + 1, n)?));
                i += 1 + n;
            }
            0x08 => {
                let n = u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize;
                cur.push(Tok::Word(text(b, i + 2, n)?));
                i += 2 + n;
            }
            0x09 | 0x12 => {
                let n = int(b, i)? as usize;
                cur.push(Tok::Word(text(b, i + 4, n)?));
                i += 4 + n;
            }
            0x0A => cur.push(Tok::Bool(true)),
            0x0B => cur.push(Tok::Bool(false)),
            0x0C => {
                cur.push(Tok::Ptr(int(b, i)? as i64));
                i += 4;
            }
            0x0D | 0x0E => {
                let n = *b.get(i)? as usize;
                let part = text(b, i + 1, n)?;
                i += 1 + n;
                parts.push(part);
                if tag == 0x0D {
                    let full = parts.join("-");
                    parts.clear();
                    if full.starts_with("End-of-") {
                        break;
                    }
                    name = Some(full);
                }
            }
            0x0F => cur.push(Tok::Word("{".into())),
            0x10 => cur.push(Tok::Word("}".into())),
            0x11 => {
                if let Some(n) = name.take() {
                    recs.push(Rec { name: n, toks: std::mem::take(&mut cur) });
                }
            }
            0x13 | 0x14 => {
                for k in 0..3 {
                    cur.push(Tok::Num(dbl(b, i + 8 * k)?));
                }
                i += 24;
            }
            0x15 => {
                cur.push(Tok::Word(format!("enum{}", int(b, i)?)));
                i += 4;
            }
            _ => return None,
        }
    }
    Some((version, recs))
}

/// AutoCAD's ACIS text in DXF: each character c (but space) is 159 - c;
/// a `^` is written `^ `.
pub fn decrypt(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' => out.push(' '),
            '^' if it.peek() == Some(&' ') => {
                it.next();
                out.push((159 - b'^') as char);
            }
            c if (c as u32) < 159 && c as u32 > 32 => out.push(char::from_u32(159 - c as u32).unwrap_or(c)),
            c => out.push(c),
        }
    }
    out
}

pub fn encrypt(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + 8);
    for c in line.chars() {
        match c {
            ' ' => out.push(' '),
            c if (c as u32) < 127 && c as u32 > 32 => {
                let e = (159 - c as u32) as u8 as char;
                out.push(e);
                if e == '^' {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }
    out
}

struct Model {
    recs: Vec<Rec>,
    /// Tokens before each record's own fields (attribute, history...).
    prefix: usize,
}

impl Model {
    fn rec(&self, p: i64) -> Option<&Rec> {
        if p < 0 { None } else { self.recs.get(p as usize) }
    }
    fn own<'a>(&self, r: &'a Rec) -> &'a [Tok] {
        &r.toks[self.prefix.min(r.toks.len())..]
    }
    fn ptrs(&self, r: &Rec) -> Vec<i64> {
        self.own(r).iter().filter_map(|t| if let Tok::Ptr(p) = t { Some(*p) } else { None }).collect()
    }
    fn nums(&self, r: &Rec) -> Vec<f64> {
        self.own(r).iter().filter_map(|t| if let Tok::Num(v) = t { Some(*v) } else { None }).collect()
    }
    /// The first sense word (forward/reversed) after the record's fields.
    fn reversed(&self, r: &Rec) -> bool {
        let own = self.own(r);
        own.iter()
            .find_map(|t| match t {
                Tok::Word(w) if w == "forward" || w == "reversed" => Some(w == "reversed"),
                Tok::Bool(b) => Some(*b),
                _ => None,
            })
            // ACIS 1 writes 0 / 1 instead.
            .or_else(|| own.iter().find_map(|t| if let Tok::Num(v) = t { Some(*v == 1.0) } else { None }))
            == Some(true)
    }
    fn ptr(&self, r: &Rec, k: usize) -> i64 {
        self.ptrs(r).get(k).copied().unwrap_or(-1)
    }
    fn point(&self, vertex: i64) -> Option<DVec3> {
        let v = self.rec(vertex)?;
        let p = self.rec(*self.ptrs(v).last()?)?;
        let n = self.nums(p);
        (n.len() >= 3).then(|| DVec3::new(n[0], n[1], n[2]))
    }
}

/// Tessellates ACIS data: SAT text (lines joined by newlines) or SAB.
pub fn tessellate_sat(text: &str) -> Option<Tess> {
    let (v, recs) = parse_sat(text)?;
    build(v, recs)
}

pub fn tessellate_sab(bytes: &[u8]) -> Option<Tess> {
    let (v, recs) = parse_sab(bytes)?;
    build(v, recs)
}

/// Every vector a 3D point list in one plane: unit normal by Newell.
fn newell(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        n += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    n.normalize_or(DVec3::Z)
}

fn perp_of(n: DVec3) -> DVec3 {
    let a = if n.x.abs() < 0.9 { DVec3::X } else { DVec3::Y };
    (a - n * a.dot(n)).normalize()
}

const STEP: f64 = PI / 18.0; // 10 degrees

fn build(_version: u32, recs: Vec<Rec>) -> Option<Tess> {
    let body_len = recs.iter().find(|r| r.name == "body")?.toks.len();
    let m = Model { prefix: body_len.saturating_sub(3).max(1), recs };
    let mut out = Tess { planar: true, ..Default::default() };
    let mut edge_cache: HashMap<i64, Vec<DVec3>> = HashMap::new();
    for (bi, body) in m.recs.iter().enumerate().filter(|(_, r)| r.name == "body") {
        let _ = bi;
        let xf = m.rec(m.ptr(body, 2)).map(|t| transform_of(&m, t)).unwrap_or(DMat4::IDENTITY);
        let start = out.pos.len();
        let edge_start = out.edges.len();
        let mut lump = m.ptr(body, 0);
        let mut guard = 0;
        while let Some(l) = m.rec(lump) {
            let mut shell = m.ptr(l, 1);
            while let Some(s) = m.rec(shell) {
                let mut face = m.ptr(s, 2);
                while let Some(f) = m.rec(face) {
                    face_tris(&m, f, &mut edge_cache, &mut out);
                    face = m.ptr(f, 0);
                    guard += 1;
                    if guard > 1_000_000 {
                        return None;
                    }
                }
                shell = m.ptr(s, 0);
            }
            lump = m.ptr(l, 0);
        }
        let _ = edge_start;
        if xf != DMat4::IDENTITY {
            let lin = DMat3::from_mat4(xf);
            for p in &mut out.pos[start..] {
                *p = xf.transform_point3(*p);
            }
            for n in &mut out.nrm[start..] {
                *n = (lin.inverse().transpose() * *n).normalize_or_zero();
            }
            if lin.determinant() < 0.0 {
                // Mirrored: keep the faces facing out.
                for t in out.tris.iter_mut().filter(|t| t[0] as usize >= start) {
                    t.swap(1, 2);
                }
            }
        }
    }
    // Every edge once.
    let mut keys: Vec<&i64> = edge_cache.keys().collect();
    keys.sort();
    let xf_all = m.recs.iter().find(|r| r.name == "body").and_then(|b| m.rec(m.ptr(b, 2))).map(|t| transform_of(&m, t)).unwrap_or(DMat4::IDENTITY);
    for k in keys {
        let e = &edge_cache[k];
        if e.len() >= 2 && e.first() != e.last() || e.len() > 2 {
            out.edges.push(e.iter().map(|p| xf_all.transform_point3(*p)).collect());
        }
    }
    (!out.tris.is_empty() || !out.edges.is_empty()).then_some(out)
}

/// ACIS "transform": 3x3 (rows), translation, scale.
fn transform_of(m: &Model, t: &Rec) -> DMat4 {
    let n = m.nums(t);
    if n.len() < 12 {
        return DMat4::IDENTITY;
    }
    let s = n.get(12).copied().filter(|s| *s != 0.0).unwrap_or(1.0);
    let r = DMat3::from_cols(DVec3::new(n[0], n[1], n[2]), DVec3::new(n[3], n[4], n[5]), DVec3::new(n[6], n[7], n[8])) * s;
    DMat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), DVec3::new(n[9], n[10], n[11]).extend(1.0))
}

/// The points along an edge, start to end.
fn edge_points(m: &Model, edge: i64, cache: &mut HashMap<i64, Vec<DVec3>>) -> Vec<DVec3> {
    if let Some(p) = cache.get(&edge) {
        return p.clone();
    }
    let pts = (|| {
        let e = m.rec(edge)?;
        let p = m.ptrs(e);
        let (a, b) = (m.point(*p.first()?)?, m.point(*p.get(1)?)?);
        let curve = p.get(3).and_then(|c| m.rec(*c));
        let rev = m.reversed(e);
        Some(match curve {
            Some(c) if c.name == "ellipse-curve" => {
                let n = m.nums(c);
                if n.len() < 10 {
                    return Some(vec![a, b]);
                }
                let center = DVec3::new(n[0], n[1], n[2]);
                let normal = DVec3::new(n[3], n[4], n[5]).normalize_or(DVec3::Z);
                let major = DVec3::new(n[6], n[7], n[8]);
                let (r, ratio) = (major.length(), n[9]);
                let x = major / r;
                let y = normal.cross(x);
                let ang = |p: DVec3| {
                    let d = p - center;
                    (d.dot(y) / ratio.max(1e-12)).atan2(d.dot(x))
                };
                let at = |t: f64| center + x * r * t.cos() + y * r * ratio * t.sin();
                let (ta, tb) = (ang(a), ang(b));
                let dir = if rev { -1.0 } else { 1.0 };
                let full = a.distance(b) < 1e-9 * r.max(1.0);
                let sweep = if full { TAU } else { ((tb - ta) * dir).rem_euclid(TAU) };
                let k = ((sweep / STEP).ceil() as usize).max(if full { 8 } else { 1 });
                let mut v: Vec<DVec3> = (0..=k).map(|i| at(ta + dir * sweep * i as f64 / k as f64)).collect();
                v[0] = a;
                v[k] = b;
                v
            }
            _ => {
                if a.distance(b) < 1e-12 {
                    vec![a]
                } else {
                    vec![a, b]
                }
            }
        })
    })()
    .unwrap_or_default();
    cache.insert(edge, pts.clone());
    pts
}

/// The loops of a face as point rings, in coedge order.
fn face_loops(m: &Model, f: &Rec, cache: &mut HashMap<i64, Vec<DVec3>>) -> Vec<Vec<DVec3>> {
    let mut loops = Vec::new();
    let mut lp = m.ptr(f, 1);
    let mut guard = 0;
    while let Some(l) = m.rec(lp) {
        let first = m.ptr(l, 1);
        let mut ring: Vec<DVec3> = Vec::new();
        let mut ce = first;
        while let Some(c) = m.rec(ce) {
            let mut pts = edge_points(m, m.ptr(c, 3), cache);
            if m.reversed(c) {
                pts.reverse();
            }
            for p in pts {
                if ring.last().is_none_or(|q| *q != p) {
                    ring.push(p);
                }
            }
            ce = m.ptr(c, 0);
            guard += 1;
            if ce == first || ce < 0 || guard > 1_000_000 {
                break;
            }
        }
        if ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        if !ring.is_empty() {
            loops.push(ring);
        }
        lp = m.ptr(l, 0);
        if guard > 1_000_000 {
            break;
        }
    }
    loops
}

/// A surface with (u, v) coordinates: u goes round (periodic) unless flat.
enum Surf {
    Plane { o: DVec3, x: DVec3, y: DVec3 },
    /// Cylinders are cones with no slope.
    Cone { c: DVec3, x: DVec3, y: DVec3, z: DVec3, r: f64, ratio: f64, slope: f64 },
    Sphere { c: DVec3, x: DVec3, y: DVec3, z: DVec3, r: f64 },
    Torus { c: DVec3, x: DVec3, y: DVec3, z: DVec3, big: f64, small: f64 },
}

impl Surf {
    fn periodic(&self) -> bool {
        !matches!(self, Surf::Plane { .. })
    }
    /// How long a unit of u is, to keep triangles even.
    fn u_scale(&self) -> f64 {
        match self {
            Surf::Plane { .. } => 1.0,
            Surf::Cone { r, .. } => *r,
            Surf::Sphere { r, .. } => *r,
            Surf::Torus { big, .. } => *big,
        }
    }
    fn v_scale(&self) -> f64 {
        match self {
            Surf::Sphere { r, .. } => *r,
            Surf::Torus { small, .. } => *small,
            _ => 1.0,
        }
    }
    /// (u, v) of a point; `None` where u means nothing (apex, poles).
    fn uv(&self, p: DVec3) -> Option<DVec2> {
        match self {
            Surf::Plane { o, x, y } => Some(DVec2::new((p - *o).dot(*x), (p - *o).dot(*y))),
            Surf::Cone { c, x, y, z, r, ratio, slope } => {
                let d = p - *c;
                let v = d.dot(*z);
                let k = 1.0 + v * slope / r;
                if (k * r).abs() < 1e-9 * r.max(1.0) {
                    return None;
                }
                Some(DVec2::new((d.dot(*y) / (ratio * k)).atan2(d.dot(*x) / k), v))
            }
            Surf::Sphere { c, x, y, z, r } => {
                let d = p - *c;
                let s = (d.dot(*z) / r).clamp(-1.0, 1.0);
                if s.abs() > 1.0 - 1e-12 {
                    return None;
                }
                Some(DVec2::new(d.dot(*y).atan2(d.dot(*x)), s.asin()))
            }
            Surf::Torus { c, x, y, z, big, .. } => {
                let d = p - *c;
                let h = d.dot(*z);
                let radial = (d - *z * h).length();
                Some(DVec2::new(d.dot(*y).atan2(d.dot(*x)), h.atan2(radial - big)))
            }
        }
    }
    fn at(&self, q: DVec2) -> DVec3 {
        let (u, v) = (q.x, q.y);
        match self {
            Surf::Plane { o, x, y } => *o + *x * u + *y * v,
            Surf::Cone { c, x, y, z, r, ratio, slope } => {
                let k = 1.0 + v * slope / r;
                *c + *z * v + (*x * u.cos() + *y * ratio * u.sin()) * r * k
            }
            Surf::Sphere { c, x, y, z, r } => *c + (*x * u.cos() * v.cos() + *y * u.sin() * v.cos() + *z * v.sin()) * *r,
            Surf::Torus { c, x, y, z, big, small } => *c + (*x * u.cos() + *y * u.sin()) * (big + small * v.cos()) + *z * small * v.sin(),
        }
    }
    /// Along du x dv; at an apex or pole, from just beside it.
    fn normal(&self, q: DVec2) -> DVec3 {
        let n = self.normal_at(q);
        if n != DVec3::ZERO {
            return n;
        }
        let d = 1e-4 * (1.0 + q.y.abs());
        [self.normal_at(q - DVec2::new(0.0, d)), self.normal_at(q + DVec2::new(0.0, d))].into_iter().find(|n| *n != DVec3::ZERO).unwrap_or(DVec3::ZERO)
    }
    fn normal_at(&self, q: DVec2) -> DVec3 {
        let h = 1e-6;
        let du = self.at(q + DVec2::new(h, 0.0)) - self.at(q - DVec2::new(h, 0.0));
        let dv = self.at(q + DVec2::new(0.0, h)) - self.at(q - DVec2::new(0.0, h));
        du.cross(dv).normalize_or_zero()
    }
    /// Where v ends at a point (cone apex, sphere poles), below and above.
    fn poles(&self) -> (Option<f64>, Option<f64>) {
        match self {
            Surf::Cone { r, slope, .. } if slope.abs() > 1e-12 => {
                let apex = -r / slope;
                if apex > 0.0 { (None, Some(apex)) } else { (Some(apex), None) }
            }
            Surf::Sphere { .. } => (Some(-FRAC_PI_2), Some(FRAC_PI_2)),
            _ => (None, None),
        }
    }
}

fn surface_of(m: &Model, s: &Rec) -> Option<(Surf, Option<bool>)> {
    let n = m.nums(s);
    let v3 = |k: usize| DVec3::new(n[k], n[k + 1], n[k + 2]);
    Some(match s.name.as_str() {
        "plane-surface" if n.len() >= 6 => {
            let z = v3(3).normalize_or(DVec3::Z);
            let x = if n.len() >= 9 { (v3(6) - z * v3(6).dot(z)).normalize_or(perp_of(z)) } else { perp_of(z) };
            (Surf::Plane { o: v3(0), x, y: z.cross(x) }, Some(false))
        }
        "cone-surface" if n.len() >= 10 => {
            let z = v3(3).normalize_or(DVec3::Z);
            let major = v3(6);
            let r = major.length();
            let x = major / r;
            let (sin, cos) = if n.len() >= 12 { (n[10], n[11]) } else { (0.0, 1.0) };
            let slope = if cos.abs() > 1e-12 { sin / cos } else { 0.0 };
            // Text says which way its normal points; binary does not here.
            let sense = s.toks.iter().find_map(|t| match t {
                Tok::Word(w) if w == "forward" || w == "reversed" => Some(w == "reversed"),
                _ => None,
            });
            (Surf::Cone { c: v3(0), x, y: z.cross(x), z, r, ratio: n[9], slope }, sense)
        }
        "sphere-surface" if n.len() >= 4 => {
            let r = n[3];
            let x = if n.len() >= 7 { v3(4).normalize_or(DVec3::X) } else { DVec3::X };
            let z = if n.len() >= 10 { v3(7).normalize_or(DVec3::Z) } else { perp_of(x) };
            let x = (x - z * x.dot(z)).normalize_or(perp_of(z));
            (Surf::Sphere { c: v3(0), x, y: z.cross(x), z, r: r.abs() }, Some(r < 0.0))
        }
        "torus-surface" if n.len() >= 8 => {
            let z = v3(3).normalize_or(DVec3::Z);
            let x = if n.len() >= 11 { v3(8) } else { perp_of(z) };
            let x = (x - z * x.dot(z)).normalize_or(perp_of(z));
            (Surf::Torus { c: v3(0), x, y: z.cross(x), z, big: n[6], small: n[7].abs() }, Some(n[7] < 0.0))
        }
        _ => return None,
    })
}

/// Even-odd inside test.
fn inside(rings: &[Vec<DVec2>], p: DVec2) -> bool {
    let mut odd = false;
    for r in rings {
        for i in 0..r.len() {
            let (a, b) = (r[i], r[(i + 1) % r.len()]);
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                odd = !odd;
            }
        }
    }
    odd
}

fn seg_dist(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let d = b - a;
    let t = if d.length_squared() > 0.0 { ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + d * t)
}

/// Triangles of one face, added to `out`.
fn face_tris(m: &Model, f: &Rec, cache: &mut HashMap<i64, Vec<DVec3>>, out: &mut Tess) {
    let loops = face_loops(m, f, cache);
    if loops.iter().all(|l| l.len() < 2) && !loops.is_empty() {
        return;
    }
    let reversed = m.reversed(f);
    let surf = m.rec(m.ptr(f, 4)).and_then(|s| surface_of(m, s));
    if !matches!(surf, Some((Surf::Plane { .. }, _))) {
        out.planar = false;
    }
    // Unknown surfaces: flattened onto the plane of their boundary.
    let (surf, surf_rev) = match surf {
        Some(s) => s,
        None => {
            let Some(l) = loops.iter().max_by_key(|l| l.len()) else { return };
            if l.len() < 3 {
                return;
            }
            let z = newell(l);
            let x = perp_of(z);
            (Surf::Plane { o: l[0], x, y: z.cross(x) }, None)
        }
    };
    let (us, vs) = (surf.u_scale().max(1e-12), surf.v_scale().max(1e-12));
    let scale = |q: DVec2| DVec2::new(q.x * us, q.y * vs);

    // Rings in (u, v), scaled; each point remembers its exact 3D point.
    let mut rings: Vec<Vec<DVec2>> = Vec::new();
    let mut exact: Vec<Vec<Option<DVec3>>> = Vec::new();
    // Directed boundary pieces, for telling which side the face is on.
    let mut sides: Vec<(DVec2, DVec2)> = Vec::new();
    let mut girdles: Vec<(Vec<DVec2>, Vec<DVec3>, f64)> = Vec::new();
    for l in &loops {
        let mut uv: Vec<DVec2> = Vec::new();
        let mut pts: Vec<DVec3> = Vec::new();
        for p in l {
            let Some(mut q) = surf.uv(*p) else { continue };
            if surf.periodic()
                && let Some(prev) = uv.last()
            {
                q.x = prev.x + (q.x - prev.x + PI).rem_euclid(TAU) - PI;
            }
            uv.push(q);
            pts.push(*p);
        }
        if uv.len() < 2 {
            continue;
        }
        let turn = if surf.periodic() {
            let (a, b) = (uv[uv.len() - 1], uv[0]);
            let close = a.x + (b.x - a.x + PI).rem_euclid(TAU) - PI;
            close - uv[0].x
        } else {
            0.0
        };
        // Going right round: a girdle, open from start to start + turn.
        let ends_off = (turn.abs() - TAU).abs() < 0.5;
        if surf.periodic() && ends_off {
            let mut g = uv.clone();
            g.push(DVec2::new(uv[0].x + turn, uv[0].y));
            let mut gp = pts.clone();
            gp.push(pts[0]);
            girdles.push((g, gp, turn.signum()));
            continue;
        }
        if uv.len() < 3 {
            continue;
        }
        rings.push(uv.iter().map(|q| scale(*q)).collect());
        exact.push(pts.into_iter().map(Some).collect());
    }
    // Loops of a periodic face share one window of u (unscaled `base`).
    if surf.periodic() {
        let base = girdles
            .first()
            .map(|g| g.0.iter().map(|q| q.x).fold(f64::MAX, f64::min))
            .or_else(|| rings.first().map(|r| r.iter().map(|q| q.x).fold(f64::MAX, f64::min) / us))
            .unwrap_or(0.0);
        for r in rings.iter_mut() {
            let mid = r.iter().map(|q| q.x).sum::<f64>() / r.len() as f64 / us;
            let shift = ((mid - base) / TAU).floor() * TAU * us;
            r.iter_mut().for_each(|q| q.x -= shift);
        }
        for g in &mut girdles {
            let lo = g.0.iter().map(|q| q.x).fold(f64::MAX, f64::min);
            let shift = ((lo - base) / TAU).round() * TAU;
            g.0.iter_mut().for_each(|q| q.x -= shift);
        }
    }
    // Directed boundary pieces, for telling which side the face is on.
    for r in &rings {
        for i in 0..r.len() {
            sides.push((r[i], r[(i + 1) % r.len()]));
        }
    }
    for g in &girdles {
        for w in g.0.windows(2) {
            sides.push((scale(w[0]), scale(w[1])));
        }
    }
    // Which way the face's normal points against du x dv, when known:
    // a face lies left of its loops seen from its normal.
    let known = surf_rev.map(|r| if r != reversed { -1.0 } else { 1.0 });
    let (pole_lo, pole_hi) = surf.poles();
    girdles.sort_by(|a, b| {
        let ma = a.0.iter().map(|q| q.y).sum::<f64>() / a.0.len() as f64;
        let mb = b.0.iter().map(|q| q.y).sum::<f64>() / b.0.len() as f64;
        ma.total_cmp(&mb)
    });
    // Points along a made-up side (a seam, a line to a pole), where it
    // curves: sphere and torus sides are arcs.
    let curved_v = matches!(surf, Surf::Sphere { .. } | Surf::Torus { .. });
    let bridge = |ring: &mut Vec<DVec2>, ex: &mut Vec<Option<DVec3>>, a: DVec2, b: DVec2| {
        let k = if curved_v { ((b.y - a.y).abs() / STEP).ceil() as usize } else { 1 };
        for i in 1..k {
            ring.push(scale(a + (b - a) * (i as f64 / k as f64)));
            ex.push(None);
        }
    };
    // Girdles going +u with the face on the left have it above them.
    let mut gi = 0;
    while gi < girdles.len() {
        let (g, gp, dir) = &girdles[gi];
        // Run each girdle the +u way.
        let (g, gp): (Vec<DVec2>, Vec<DVec3>) = if *dir < 0.0 { (g.iter().rev().copied().collect(), gp.iter().rev().copied().collect()) } else { (g.clone(), gp.clone()) };
        let face_above = known.map(|s| (*dir > 0.0) == (s > 0.0));
        let pair = gi + 1 < girdles.len() && face_above != Some(false);
        if pair {
            let (h, hp, hdir) = &girdles[gi + 1];
            let (mut h, hp): (Vec<DVec2>, Vec<DVec3>) = if *hdir < 0.0 { (h.iter().rev().copied().collect(), hp.iter().rev().copied().collect()) } else { (h.clone(), hp.clone()) };
            // Line the upper one up with the lower one's window.
            let shift = ((h[0].x - g[0].x) / TAU).round() * TAU;
            h.iter_mut().for_each(|q| q.x -= shift);
            let mut ring: Vec<DVec2> = g.iter().map(|q| scale(*q)).collect();
            let mut ex: Vec<Option<DVec3>> = gp.iter().map(|p| Some(*p)).collect();
            // Up the far side, back along the upper girdle, down again.
            bridge(&mut ring, &mut ex, g[g.len() - 1], h[h.len() - 1]);
            for k in (0..h.len()).rev() {
                ring.push(scale(h[k]));
                ex.push(Some(hp[k]));
            }
            bridge(&mut ring, &mut ex, h[0], g[0]);
            rings.push(ring);
            exact.push(ex);
            gi += 2;
            continue;
        }
        // One girdle: the face runs to a pole on its side.
        let above = face_above.unwrap_or(pole_hi.is_some());
        let pole = if above { pole_hi } else { pole_lo };
        let Some(pv) = pole else {
            gi += 1;
            continue;
        };
        let mut ring: Vec<DVec2> = g.iter().map(|q| scale(*q)).collect();
        let mut ex: Vec<Option<DVec3>> = gp.iter().map(|p| Some(*p)).collect();
        let (u0, u1) = (g[0].x, g[g.len() - 1].x);
        let k = ((u1 - u0).abs() / STEP).ceil().max(2.0) as usize;
        bridge(&mut ring, &mut ex, g[g.len() - 1], DVec2::new(u1, pv));
        for i in 0..=k {
            let u = u1 + (u0 - u1) * i as f64 / k as f64;
            ring.push(scale(DVec2::new(u, pv)));
            ex.push(None);
        }
        bridge(&mut ring, &mut ex, DVec2::new(u0, pv), g[0]);
        rings.push(ring);
        exact.push(ex);
        gi += 1;
    }
    // No loops at all: the whole surface (a ball, a ring).
    if rings.is_empty() {
        let (lo, hi) = match (&surf, pole_lo, pole_hi) {
            (Surf::Torus { .. }, _, _) => (-PI, PI),
            (_, Some(a), Some(b)) => (a, b),
            _ => return,
        };
        let (mut ring, mut ex) = (Vec::new(), Vec::new());
        let k = (TAU / STEP).ceil() as usize;
        for i in 0..=k {
            ring.push(scale(DVec2::new(TAU * i as f64 / k as f64, lo)));
            ex.push(None);
        }
        bridge(&mut ring, &mut ex, DVec2::new(TAU, lo), DVec2::new(TAU, hi));
        for i in 0..=k {
            ring.push(scale(DVec2::new(TAU * (k - i) as f64 / k as f64, hi)));
            ex.push(None);
        }
        bridge(&mut ring, &mut ex, DVec2::new(0.0, hi), DVec2::new(0.0, lo));
        exact.push(ex);
        rings.push(ring);
    }

    // Constrained Delaunay over the rings, with inner points on curved faces.
    use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
    let mut cdt: ConstrainedDelaunayTriangulation<Point2<f64>> = ConstrainedDelaunayTriangulation::new();
    let mut known_pts: HashMap<usize, DVec3> = HashMap::new();
    for (r, ex) in rings.iter().zip(&exact) {
        let mut handles = Vec::new();
        for (q, e) in r.iter().zip(ex) {
            let Ok(h) = cdt.insert(Point2::new(q.x, q.y)) else { continue };
            if let Some(p) = e {
                known_pts.entry(h.index()).or_insert(*p);
            }
            handles.push(h);
        }
        for i in 0..handles.len() {
            let (a, b) = (handles[i], handles[(i + 1) % handles.len()]);
            if a != b {
                let _ = cdt.try_add_constraint(a, b);
            }
        }
    }
    let (lo, hi) = rings.iter().flatten().fold((DVec2::splat(f64::MAX), DVec2::splat(f64::MIN)), |(lo, hi), q| (lo.min(*q), hi.max(*q)));
    if surf.periodic() {
        let su = STEP * us;
        let sv = if matches!(surf, Surf::Cone { .. }) { f64::MAX } else { STEP * vs };
        let nu = ((hi.x - lo.x) / su).floor() as i64;
        let nv = if sv == f64::MAX { 0 } else { ((hi.y - lo.y) / sv).floor() as i64 };
        if nu * nv.max(1) < 200_000 {
            for i in 1..=nu {
                for j in 1..=nv {
                    let q = DVec2::new(lo.x + su * i as f64, lo.y + sv * j as f64);
                    let near = rings.iter().any(|r| (0..r.len()).any(|k| seg_dist(q, r[k], r[(k + 1) % r.len()]) < 0.35 * su.min(sv)));
                    if !near && inside(&rings, q) {
                        let _ = cdt.insert(Point2::new(q.x, q.y));
                    }
                }
            }
        }
    }
    let unscale = |q: DVec2| DVec2::new(q.x / us, q.y / vs);
    let mut local: HashMap<usize, u32> = HashMap::new();
    let mut tris: Vec<[u32; 3]> = Vec::new();
    let first = out.pos.len();
    for face in cdt.inner_faces() {
        let vs3 = face.vertices();
        let pts: Vec<DVec2> = vs3.iter().map(|v| DVec2::new(v.position().x, v.position().y)).collect();
        let c = (pts[0] + pts[1] + pts[2]) / 3.0;
        if !inside(&rings, c) {
            continue;
        }
        let mut idx = [0u32; 3];
        for (k, v) in vs3.iter().enumerate() {
            let key = v.fix().index();
            idx[k] = *local.entry(key).or_insert_with(|| {
                let q = unscale(pts[k]);
                let p = known_pts.get(&key).copied().unwrap_or_else(|| surf.at(q));
                out.pos.push(p);
                out.nrm.push(surf.normal(q));
                (out.pos.len() - 1) as u32
            });
        }
        let (a, b, c3) = (out.pos[idx[0] as usize], out.pos[idx[1] as usize], out.pos[idx[2] as usize]);
        if (b - a).cross(c3 - a).length_squared() < 1e-24 * (b - a).length_squared().max(1e-300) {
            continue;
        }
        tris.push(idx);
    }
    // Face normal against du x dv: known, or from which side of its
    // boundary the face lies.
    let sign = known.unwrap_or_else(|| {
        let span = (hi - lo).length().max(1e-12);
        let mut votes = 0.0;
        for (a, b) in sides.iter().take(64) {
            let d = *b - *a;
            if d.length() < 1e-12 {
                continue;
            }
            let left = (*a + *b) * 0.5 + d.perp().normalize() * span * 1e-4;
            votes += if inside(&rings, left) { 1.0 } else { -1.0 };
        }
        if votes < 0.0 { -1.0 } else { 1.0 }
    });
    if sign < 0.0 {
        for t in &mut tris {
            t.swap(1, 2);
        }
        for n in &mut out.nrm[first..] {
            *n = -*n;
        }
    }
    // Flat faces: one normal.
    if let Surf::Plane { x, y, .. } = surf {
        let n = x.cross(y) * sign;
        out.nrm[first..].iter_mut().for_each(|v| *v = n);
    }
    out.tris.extend(tris);
}

// --- writing ---------------------------------------------------------------

/// SAT text (version 400) of a closed triangle solid; coplanar triangles
/// become one face. `None` if the mesh has open edges.
pub fn write_sat(pos: &[DVec3], tris: &[[u32; 3]]) -> Option<Vec<String>> {
    if tris.is_empty() {
        return None;
    }
    let n = |t: &[u32; 3]| (pos[t[1] as usize] - pos[t[0] as usize]).cross(pos[t[2] as usize] - pos[t[0] as usize]).normalize_or_zero();
    // Half-edges and their twins.
    let mut twin: HashMap<(u32, u32), usize> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for i in 0..3 {
            twin.insert((t[i], t[(i + 1) % 3]), k);
        }
    }
    for t in tris {
        for i in 0..3 {
            if !twin.contains_key(&(t[(i + 1) % 3], t[i])) {
                return None;
            }
        }
    }
    // Faces: coplanar neighbours together.
    let size = pos.iter().fold(0.0f64, |m, p| m.max(p.abs().max_element())).max(1.0);
    let mut face_of = vec![usize::MAX; tris.len()];
    let mut faces: Vec<(DVec3, DVec3)> = Vec::new();
    for s in 0..tris.len() {
        if face_of[s] != usize::MAX {
            continue;
        }
        let id = faces.len();
        let (nn, o) = (n(&tris[s]), pos[tris[s][0] as usize]);
        faces.push((nn, o));
        let mut stack = vec![s];
        face_of[s] = id;
        while let Some(k) = stack.pop() {
            let t = tris[k];
            for i in 0..3 {
                let Some(&j) = twin.get(&(t[(i + 1) % 3], t[i])) else { continue };
                if face_of[j] == usize::MAX && n(&tris[j]).dot(nn) > 1.0 - 1e-10 && (pos[tris[j][0] as usize] - o).dot(nn).abs() < 1e-9 * size {
                    face_of[j] = id;
                    stack.push(j);
                }
            }
        }
    }
    // Each face's boundary half-edges, chained into loops.
    let mut loops_of: Vec<Vec<Vec<(u32, u32)>>> = vec![Vec::new(); faces.len()];
    let mut bnd: Vec<HashMap<u32, Vec<u32>>> = vec![HashMap::new(); faces.len()];
    for (k, t) in tris.iter().enumerate() {
        for i in 0..3 {
            let (a, b) = (t[i], t[(i + 1) % 3]);
            if face_of[twin[&(b, a)]] != face_of[k] {
                bnd[face_of[k]].entry(a).or_default().push(b);
            }
        }
    }
    for (f, map) in bnd.iter_mut().enumerate() {
        let mut starts: Vec<u32> = map.keys().copied().collect();
        starts.sort();
        for s in starts {
            while let Some(next) = map.get_mut(&s).and_then(|v| v.pop()) {
                let mut lp = vec![(s, next)];
                let mut cur = next;
                let mut guard = 0;
                while cur != s && guard < 1_000_000 {
                    let Some(nx) = map.get_mut(&cur).and_then(|v| v.pop()) else { break };
                    lp.push((cur, nx));
                    cur = nx;
                    guard += 1;
                }
                loops_of[f].push(lp);
            }
        }
    }
    // Record numbering: body, lump, shell, faces, loops, coedges, edges,
    // vertices, points, surfaces, curves.
    let mut edges: Vec<(u32, u32)> = Vec::new();
    let mut edge_id: HashMap<(u32, u32), usize> = HashMap::new();
    for lps in &loops_of {
        for lp in lps {
            for &(a, b) in lp {
                let key = (a.min(b), a.max(b));
                edge_id.entry(key).or_insert_with(|| {
                    edges.push(key);
                    edges.len() - 1
                });
            }
        }
    }
    let mut verts: Vec<u32> = edges.iter().flat_map(|e| [e.0, e.1]).collect();
    verts.sort();
    verts.dedup();
    let vert_id: HashMap<u32, usize> = verts.iter().enumerate().map(|(i, v)| (*v, i)).collect();
    let nf = faces.len();
    let nl: usize = loops_of.iter().map(|l| l.len()).sum();
    let nc: usize = loops_of.iter().flatten().map(|l| l.len()).sum();
    let (r_face, r_loop) = (3, 3 + nf);
    let r_coedge = r_loop + nl;
    let r_edge = r_coedge + nc;
    let r_vert = r_edge + edges.len();
    let r_point = r_vert + verts.len();
    let r_surf = r_point + verts.len();
    let r_curve = r_surf + nf;
    let total = r_curve + edges.len();
    let num = |v: f64| {
        let s = format!("{v}");
        if s == "-0" { "0".to_string() } else { s }
    };
    let v3 = |p: DVec3| format!("{} {} {}", num(p.x), num(p.y), num(p.z));
    let mut recs: Vec<String> = Vec::with_capacity(total);
    recs.push("body $-1 $1 $-1 $-1 #".into());
    recs.push("lump $-1 $-1 $2 $0 #".into());
    recs.push(format!("shell $-1 $-1 $-1 ${r_face} $-1 $1 #"));
    // Loops and coedges in order, with each coedge's place.
    let mut loop_first = Vec::new();
    let mut coedge_of: HashMap<(u32, u32), usize> = HashMap::new();
    let mut c = r_coedge;
    let mut l = r_loop;
    for lps in &loops_of {
        loop_first.push(l);
        for lp in lps {
            for &he in lp {
                coedge_of.insert(he, c);
                c += 1;
            }
            l += 1;
        }
    }
    for (f, first) in loop_first.iter().enumerate() {
        let next = if f + 1 < nf { format!("${}", r_face + f + 1) } else { "$-1".into() };
        recs.push(format!("face $-1 {next} ${first} $2 $-1 ${} forward single #", r_surf + f));
    }
    let mut l = r_loop;
    let mut c = r_coedge;
    for (f, lps) in loops_of.iter().enumerate() {
        for (k, lp) in lps.iter().enumerate() {
            let next = if k + 1 < lps.len() { format!("${}", l + 1) } else { "$-1".into() };
            recs.push(format!("loop $-1 {next} ${c} ${} #", r_face + f));
            l += 1;
            c += lp.len();
        }
    }
    let mut l = r_loop;
    for lps in &loops_of {
        for lp in lps {
            let base = coedge_of[&lp[0]];
            let m = lp.len();
            for (i, &(a, b)) in lp.iter().enumerate() {
                let me = base + i;
                let (nx, pv) = (base + (i + 1) % m, base + (i + m - 1) % m);
                let partner = coedge_of.get(&(b, a)).copied().unwrap_or(me);
                let e = edge_id[&(a.min(b), a.max(b))];
                let sense = if a < b { "forward" } else { "reversed" };
                recs.push(format!("coedge $-1 ${nx} ${pv} ${partner} ${} {sense} ${l} $-1 #", r_edge + e));
            }
            l += 1;
        }
    }
    for (k, &(a, b)) in edges.iter().enumerate() {
        let ce = coedge_of.get(&(a, b)).or_else(|| coedge_of.get(&(b, a))).copied().unwrap_or(0);
        recs.push(format!("edge $-1 ${} ${} ${ce} ${} forward #", r_vert + vert_id[&a], r_vert + vert_id[&b], r_curve + k));
    }
    let mut vert_edge = vec![0usize; verts.len()];
    for (k, &(a, b)) in edges.iter().enumerate() {
        vert_edge[vert_id[&a]] = k;
        vert_edge[vert_id[&b]] = k;
    }
    for (i, _) in verts.iter().enumerate() {
        recs.push(format!("vertex $-1 ${} ${} #", r_edge + vert_edge[i], r_point + i));
    }
    for v in &verts {
        recs.push(format!("point $-1 {} #", v3(pos[*v as usize])));
    }
    for (nn, o) in &faces {
        let u = perp_of(*nn);
        recs.push(format!("plane-surface $-1 {} {} {} forward_v I I I I #", v3(*o), v3(*nn), v3(u)));
    }
    for &(a, b) in &edges {
        let (p, q) = (pos[a as usize], pos[b as usize]);
        recs.push(format!("straight-curve $-1 {} {} I I #", v3(p), v3((q - p).normalize_or(DVec3::X))));
    }
    let product = "TtukttakCAD";
    let acis = "ACIS 4.00 NT";
    let date = "Thu Jan 01 00:00:00 2026";
    let mut lines = vec![
        format!("400 {} 1 0", recs.len()),
        format!("{} {product} {} {acis} {} {date}", product.len(), acis.len(), date.len()),
        "1 9.9999999999999995e-07 1e-10".to_string(),
    ];
    lines.extend(recs);
    lines.push("End-of-ACIS-data".into());
    Some(lines)
}

/// `lines` (SAT 400) moved by `m`: a transform record for the body.
pub fn with_transform(lines: &[String], m: DMat4) -> Option<Vec<String>> {
    let text = lines.join("\n");
    let (version, recs) = parse_sat(&text)?;
    if version >= 700 {
        return None;
    }
    let model = Model { prefix: 1, recs };
    let bodies: Vec<usize> = model.recs.iter().enumerate().filter(|(_, r)| r.name == "body").map(|(i, _)| i).collect();
    if bodies.len() != 1 {
        return None;
    }
    let body = &model.recs[bodies[0]];
    let old = model.rec(model.ptr(body, 2)).map(|t| transform_of(&model, t)).unwrap_or(DMat4::IDENTITY);
    let t = m * old;
    let lin = DMat3::from_mat4(t);
    let s = lin.determinant().abs().cbrt();
    if s < 1e-300 {
        return None;
    }
    let r = lin * (1.0 / s);
    // Only rotation and uniform scale: ACIS keeps shear out.
    if (r.transpose() * r - DMat3::IDENTITY).to_cols_array().iter().any(|v| v.abs() > 1e-9) {
        return None;
    }
    let reflect = lin.determinant() < 0.0;
    let new_index = model.recs.len();
    let mut out: Vec<String> = lines.iter().take(header_len(lines)).cloned().collect();
    // Count goes up by one.
    if let Some(first) = out.first_mut() {
        let mut parts: Vec<String> = first.split_whitespace().map(str::to_string).collect();
        if let Some(n) = parts.get_mut(1).and_then(|n| n.parse::<usize>().ok()) {
            parts[1] = (n + 1).to_string();
        }
        *first = parts.join(" ");
    }
    for (i, r) in model.recs.iter().enumerate() {
        let mut toks: Vec<String> = r.toks.iter().map(tok_text).collect();
        if i == bodies[0] && toks.len() >= 4 {
            toks[3] = format!("${new_index}");
        }
        out.push(format!("{} {} #", r.name, toks.join(" ")));
    }
    let c = |v: f64| format!("{v}");
    out.push(format!(
        "transform $-1 {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} no_shear #",
        c(r.x_axis.x), c(r.x_axis.y), c(r.x_axis.z), c(r.y_axis.x), c(r.y_axis.y), c(r.y_axis.z), c(r.z_axis.x), c(r.z_axis.y), c(r.z_axis.z),
        c(t.w_axis.x), c(t.w_axis.y), c(t.w_axis.z), c(s),
        if r != DMat3::IDENTITY { "rotate" } else { "no_rotate" },
        if reflect { "reflect" } else { "no_reflect" }
    ));
    out.push("End-of-ACIS-data".into());
    Some(out)
}

fn tok_text(t: &Tok) -> String {
    match t {
        Tok::Ptr(p) => format!("${p}"),
        Tok::Num(v) => format!("{v}"),
        Tok::Word(w) => {
            if w.contains(char::is_whitespace) || w.is_empty() { format!("@{} {w}", w.len()) } else { w.clone() }
        }
        Tok::Bool(b) => if *b { "reversed".into() } else { "forward".into() },
    }
}

/// The SAT version a text starts with.
pub fn sat_version(text: &str) -> Option<u32> {
    text.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn volume(t: &Tess) -> f64 {
        t.tris.iter().map(|k| t.pos[k[0] as usize].dot(t.pos[k[1] as usize].cross(t.pos[k[2] as usize]))).sum::<f64>() / 6.0
    }

    /// The cone AutoCAD wrote in LibreDWG's sample Cone.dwg (r 5, h 15),
    /// moved by its transform to (10, 10, 7.5).
    pub(crate) const CONE: &str = "400 27 1 0\n16 Autodesk AutoCAD 20 ASM 223.0.1.1930 OSX 24 Mon Dec  7 20:14:21 2020\n25.39999999999999858 9.999999999999999547e-07 1.000000000000000036e-10\n\
body $-1 $1 $-1 $2 #\nlump $-1 $-1 $3 $0 #\ntransform $-1 1 0 0 0 1 0 0 0 1 10 10 7.5 1 no_rotate no_reflect no_shear #\nshell $-1 $-1 $-1 $4 $-1 $1 #\n\
face $-1 $5 $6 $3 $-1 $7 forward single #\nface $-1 $-1 $8 $3 $-1 $9 forward single #\nloop $-1 $-1 $10 $4 #\n\
cone-surface $-1 0 0 0 0 0 1 2.5 0 0 1 I I -0.3162277660168379412 0.948683298050513768 2.5 forward I I I I #\nloop $-1 $-1 $11 $5 #\n\
plane-surface $-1 0 0 -7.5 0 0 -1 -1 0 0 forward_v I I I I #\ncoedge $-1 $10 $10 $11 $12 reversed $6 $-1 #\ncoedge $-1 $11 $11 $10 $12 forward $8 $-1 #\n\
edge $-1 $13 $13 $10 $14 forward #\nvertex $-1 $12 $15 #\nellipse-curve $-1 0 0 -7.5 0 0 -1 5 0 0 1 I I #\npoint $-1 5 0 -7.5 #\nEnd-of-ACIS-data #";

    #[test]
    fn reads_a_cone() {
        let t = tessellate_sat(CONE).unwrap();
        let v = volume(&t);
        let exact = PI * 25.0 * 15.0 / 3.0;
        assert!((v - exact).abs() / exact < 0.03, "{v} vs {exact}");
        let (lo, hi) = t.pos.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
        assert!(lo.distance(DVec3::new(5.0, 5.0, 0.0)) < 1e-6 && hi.distance(DVec3::new(15.0, 15.0, 15.0)) < 1e-6, "{lo} {hi}");
        assert_eq!(t.edges.len(), 1, "the base circle");
    }

    #[test]
    fn solids_move_and_save() {
        use crate::doc::{Document, EntColor, Entity, Geom, Solid, SolidKind};
        let lines: Vec<String> = CONE.lines().map(str::to_string).collect();
        let s = crate::solid::from_acis(SolidKind::Solid, tessellate_sat(CONE).unwrap(), Some(lines.clone()));
        let moved = crate::solid::transform(&s, &(DMat4::from_translation(DVec3::new(100.0, 0.0, 0.0)) * DMat4::from_rotation_z(FRAC_PI_2)));
        let mut doc = Document::default();
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Solid(Box::new(s))));
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Solid(Box::new(moved))));
        let bytes = crate::dxf_r2000::write(&doc);
        let (back, report) = crate::dxf::load(&bytes).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let solids: Vec<&Solid> = back.entities.iter().filter_map(|e| if let Geom::Solid(s) = &e.geom { Some(&**s) } else { None }).collect();
        assert_eq!(solids.len(), 2);
        // The first as it came, word for word.
        assert_eq!(solids[0].sat.as_deref(), Some(&lines));
        // The second still a true cone (the same records), moved.
        let sat = solids[1].sat.as_ref().unwrap();
        assert!(sat.iter().any(|l| l.starts_with("cone-surface")));
        let (lo, hi) = solids[1].mesh.pos.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
        assert!(lo.distance(DVec3::new(85.0, 5.0, 0.0)) < 1e-6 && hi.distance(DVec3::new(95.0, 15.0, 15.0)) < 1e-6, "{lo} {hi}");
        assert!((solids[1].volume() - solids[0].volume()).abs() < 1e-6);
        // R12 has no solids: faces in their place.
        let (old, _) = crate::dxf::load(&crate::dxf_write::write_r12(&doc)).unwrap();
        assert!(old.entities.iter().all(|e| matches!(e.geom, Geom::Mesh(_))), "{:?}", old.entities.iter().map(|e| e.geom.kind_name()).collect::<Vec<_>>());
    }

    fn sat(recs: &[&str]) -> String {
        let mut s = format!("400 {} 1 0\n9 test test 4 ACIS 0 \n1 9.9999999999999995e-07 1e-10\n", recs.len());
        for r in recs {
            s += r;
            s += " #\n";
        }
        s + "End-of-ACIS-data"
    }

    fn closed(t: &Tess) -> bool {
        let tris: Vec<[DVec3; 3]> = t.tris.iter().map(|k| k.map(|i| t.pos[i as usize])).collect();
        let mut m = crate::doc::Solid::new(crate::doc::SolidKind::Solid, Tess::default());
        let (pos, tris) = {
            let mut tt = Tess::default();
            for k in &tris {
                let n = tt.pos.len() as u32;
                tt.pos.extend(k);
                tt.nrm.extend([DVec3::Z; 3]);
                tt.tris.push([n, n + 1, n + 2]);
            }
            (tt.pos, tt.tris)
        };
        m.mesh = std::sync::Arc::new(Tess { pos, tris, ..Default::default() });
        crate::solid::closed_mesh(&crate::doc::Geom::Solid(Box::new(m))).is_some()
    }

    #[test]
    fn reads_whole_spheres_and_tori() {
        let ball = sat(&["body $-1 $1 $-1 $-1", "lump $-1 $-1 $2 $0", "shell $-1 $-1 $-1 $3 $-1 $1", "face $-1 $-1 $-1 $2 $-1 $4 forward single", "sphere-surface $-1 1 2 3 5 1 0 0 0 0 1 forward_v I I I I"]);
        let t = tessellate_sat(&ball).unwrap();
        let exact = 4.0 / 3.0 * PI * 125.0;
        assert!((volume(&t) - exact).abs() / exact < 0.03, "{}", volume(&t));
        assert!(closed(&t));
        let ring = sat(&["body $-1 $1 $-1 $-1", "lump $-1 $-1 $2 $0", "shell $-1 $-1 $-1 $3 $-1 $1", "face $-1 $-1 $-1 $2 $-1 $4 forward single", "torus-surface $-1 0 0 0 0 0 1 5 1 1 0 0 forward_v I I I I"]);
        let t = tessellate_sat(&ring).unwrap();
        let exact = 2.0 * PI * PI * 5.0;
        assert!((volume(&t) - exact).abs() / exact < 0.03, "{}", volume(&t));
        assert!(closed(&t));
    }

    #[test]
    fn reads_a_cylinder() {
        // Radius 2, height 4: side, top, bottom; two circles.
        let cyl = sat(&[
            "body $-1 $1 $-1 $-1",
            "lump $-1 $-1 $2 $0",
            "shell $-1 $-1 $-1 $3 $-1 $1",
            "face $-1 $4 $6 $2 $-1 $9 forward single",
            "face $-1 $5 $7 $2 $-1 $10 forward single",
            "face $-1 $-1 $8 $2 $-1 $11 forward single",
            "loop $-1 $12 $14 $3",
            "loop $-1 $-1 $15 $4",
            "loop $-1 $-1 $16 $5",
            "cone-surface $-1 0 0 0 0 0 1 2 0 0 1 I I 0 1 2 forward I I I I",
            "plane-surface $-1 0 0 4 0 0 1 1 0 0 forward_v I I I I",
            "plane-surface $-1 0 0 0 0 0 -1 1 0 0 forward_v I I I I",
            "loop $-1 $-1 $13 $3",
            "coedge $-1 $13 $13 $15 $17 reversed $12 $-1",
            "coedge $-1 $14 $14 $16 $18 forward $6 $-1",
            "coedge $-1 $15 $15 $13 $17 forward $7 $-1",
            "coedge $-1 $16 $16 $14 $18 reversed $8 $-1",
            "edge $-1 $19 $19 $15 $21 forward",
            "edge $-1 $20 $20 $16 $22 forward",
            "vertex $-1 $17 $23",
            "vertex $-1 $18 $24",
            "ellipse-curve $-1 0 0 4 0 0 1 2 0 0 1 I I",
            "ellipse-curve $-1 0 0 0 0 0 1 2 0 0 1 I I",
            "point $-1 2 0 4",
            "point $-1 2 0 0",
        ]);
        let t = tessellate_sat(&cyl).unwrap();
        let exact = PI * 4.0 * 4.0;
        assert!((volume(&t) - exact).abs() / exact < 0.03, "{}", volume(&t));
        assert!(closed(&t), "faces meet along the circles");
        assert_eq!(t.edges.len(), 2);
        // Normals on the side point away from the axis.
        for (p, n) in t.pos.iter().zip(&t.nrm) {
            if p.z > 0.5 && p.z < 3.5 {
                assert!(DVec3::new(p.x, p.y, 0.0).normalize().dot(*n) > 0.99, "{p} {n}");
            }
        }
    }

    #[test]
    fn writes_a_cube_it_reads_back() {
        let p: Vec<DVec3> = (0..8).map(|i| DVec3::new((i & 1) as f64, ((i >> 1) & 1) as f64, ((i >> 2) & 1) as f64) * 2.0).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let tris: Vec<[u32; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        let sat = write_sat(&p, &tris).unwrap();
        assert_eq!(sat.iter().filter(|l| l.starts_with("face ")).count(), 6);
        assert_eq!(sat.iter().filter(|l| l.starts_with("edge ")).count(), 12);
        let t = tessellate_sat(&sat.join("\n")).unwrap();
        assert!((volume(&t) - 8.0).abs() < 1e-9, "{}", volume(&t));
        assert_eq!(t.edges.len(), 12);
        // Moved: the same cube elsewhere.
        let moved = with_transform(&sat, DMat4::from_translation(DVec3::new(10.0, 0.0, 0.0))).unwrap();
        let t = tessellate_sat(&moved.join("\n")).unwrap();
        assert!((volume(&t) - 8.0).abs() < 1e-9);
        assert!(t.pos.iter().all(|p| p.x >= 10.0 - 1e-9));
        // Encryption round trip, carets included.
        let line = "body $-1 A ^ x";
        assert_eq!(decrypt(&encrypt(line)), line);
    }
}
