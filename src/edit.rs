//! Trim, extend, fillet and chamfer.
//!
//! Curves (lines, arcs, circles, polylines) are handled as a chain of
//! primitives with a parameter `u`: `k + t` is fraction `t` along
//! primitive `k`, so `u` runs from 0 to the number of primitives.

use crate::doc::{Document, Geom, PolyVertex};
use crate::geom::{self, Prim, angle_in_plane, ccw_sweep};
use glam::DVec3;
use std::f64::consts::TAU;

/// Can this entity be trimmed or extended?
fn is_curve(g: &Geom) -> bool {
    matches!(g, Geom::Line(..) | Geom::Arc { .. } | Geom::Circle { .. } | Geom::Polyline { .. } | Geom::XLine { .. })
}

fn is_closed(g: &Geom) -> bool {
    match g {
        Geom::Circle { .. } => true,
        Geom::Polyline { closed, .. } => *closed,
        _ => false,
    }
}

/// Model-size tolerance.
fn tolerance(doc: &Document) -> f64 {
    doc.bounds().map(|(lo, hi)| (hi - lo).length()).unwrap_or(1.0).max(1.0) * 1e-9
}

/// Fraction along `p` of the point on it nearest `q`.
fn local_param(p: &Prim, q: DVec3) -> f64 {
    match *p {
        Prim::Seg(a, b) => {
            let d = b - a;
            ((q - a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0)
        }
        Prim::Arc { c, n, start, sweep, .. } => {
            let a = angle_in_plane(c, n, q);
            if sweep >= 0.0 {
                let off = (a - start).rem_euclid(TAU);
                if off <= sweep {
                    return off / sweep;
                }
                // Outside the arc: nearer end.
                let past = off - sweep;
                let before = TAU - off;
                if past < before { 1.0 } else { 0.0 }
            } else {
                let off = (start - a).rem_euclid(TAU);
                let s = -sweep;
                if off <= s {
                    return off / s;
                }
                if off - s < TAU - off { 1.0 } else { 0.0 }
            }
        }
    }
}

/// Parameter of the point on the chain nearest `q`.
fn param_of(prims: &[Prim], q: DVec3) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for (k, p) in prims.iter().enumerate() {
        let t = local_param(p, q);
        let d = p.arc_point(t).distance(q);
        if d < best.0 {
            best = (d, k as f64 + t);
        }
    }
    best.1
}

/// Where other entities cross entity `i`, as sorted parameters.
fn cut_params(doc: &Document, i: usize, prims: &[Prim]) -> Vec<f64> {
    let tol = tolerance(doc);
    let mut cuts = Vec::new();
    for (j, e) in doc.entities.iter().enumerate() {
        if j == i || !doc.is_visible(j) {
            continue;
        }
        let others = match &e.geom {
            Geom::Text(_) | Geom::Point(_) => continue,
            g => geom::prims(g),
        };
        for (k, p) in prims.iter().enumerate() {
            for q in &others {
                for x in geom::intersect(p, q, tol) {
                    cuts.push(k as f64 + local_param(p, x));
                }
            }
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    cuts
}

/// The part of curve `g` between parameters `u0 < u1`. For closed curves
/// `u1` may run past the end and wrap around.
fn sub_curve(g: &Geom, prims: &[Prim], u0: f64, u1: f64) -> Option<Geom> {
    if u1 - u0 < 1e-9 {
        return None;
    }
    match g {
        Geom::Line(a, b) => Some(Geom::Line(a.lerp(*b, u0), a.lerp(*b, u1))),
        Geom::XLine { base, dir, ray } => {
            // The ends of the stand-in segment are the endless ends.
            let (a, b) = geom::xline_ends(*base, *dir, *ray);
            let (p, q) = (a.lerp(b, u0), a.lerp(b, u1));
            let open_start = !*ray && u0 <= 1e-12;
            let open_end = u1 >= 1.0 - 1e-12;
            let d = dir.normalize_or(DVec3::X);
            Some(match (open_start, open_end) {
                (true, true) => g.clone(),
                (true, false) => Geom::XLine { base: q, dir: -d, ray: true },
                (false, true) => Geom::XLine { base: p, dir: d, ray: true },
                (false, false) => Geom::Line(p, q),
            })
        }
        Geom::Arc { center, radius, start, end, normal } => {
            let sw = ccw_sweep(*start, *end);
            Some(Geom::Arc { center: *center, radius: *radius, start: start + sw * u0, end: start + sw * u1, normal: *normal })
        }
        Geom::Circle { center, radius, normal } => {
            Some(Geom::Arc { center: *center, radius: *radius, start: TAU * u0, end: TAU * u1, normal: *normal })
        }
        Geom::Polyline { normal, .. } => {
            let n = prims.len();
            let mut verts: Vec<PolyVertex> = Vec::new();
            let mut u = u0;
            while u1 - u > 1e-9 {
                let k = (u.floor() as usize).min(n.max(1) * 4);
                let pk = &prims[k % n];
                let t0 = u - k as f64;
                let t1 = (u1 - k as f64).min(1.0);
                let bulge = match *pk {
                    Prim::Seg(..) => 0.0,
                    Prim::Arc { sweep, .. } => (sweep * (t1 - t0) / 4.0).tan(),
                };
                verts.push(PolyVertex { pos: pk.arc_point(t0), bulge });
                u = k as f64 + t1;
                if t1 >= 1.0 {
                    u = (k + 1) as f64;
                }
            }
            let last_k = ((u1 - 1e-12).floor().max(0.0)) as usize;
            let pk = &prims[last_k % n];
            verts.push(PolyVertex { pos: pk.arc_point(u1 - last_k as f64), bulge: 0.0 });
            (verts.len() >= 2).then_some(Geom::Polyline { verts, normal: *normal, closed: false })
        }
        _ => None,
    }
}

pub enum TrimResult {
    /// Replace the entity with these pieces (none = delete it).
    Pieces(Vec<Geom>),
    /// Cannot trim here, and why.
    Nothing(&'static str),
}

/// Trim entity `i` at the piece nearest `at`, using every other visible
/// entity as a cutting edge. Also returns the removed piece.
pub fn trim(doc: &Document, i: usize, at: DVec3) -> (TrimResult, Option<Geom>) {
    let g = &doc.entities[i].geom;
    if !is_curve(g) {
        return (TrimResult::Nothing("자를 수 없는 객체입니다."), None);
    }
    let prims = geom::prims(g);
    if prims.is_empty() {
        return (TrimResult::Nothing("자를 수 없는 객체입니다."), None);
    }
    let n = prims.len() as f64;
    let up = param_of(&prims, at);
    let cuts = cut_params(doc, i, &prims);
    if is_closed(g) {
        // Same point at u = 0 and u = n.
        let cuts: Vec<f64> = cuts.into_iter().map(|c| if c >= n - 1e-9 { 0.0 } else { c }).collect();
        let mut cuts = cuts;
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        if cuts.len() < 2 {
            return (TrimResult::Nothing("닫힌 객체는 두 군데 이상 교차해야 자를 수 있습니다."), None);
        }
        let a = cuts.iter().rev().find(|c| **c <= up).copied().unwrap_or(cuts[cuts.len() - 1] - n);
        let b = cuts.iter().find(|c| **c > up).copied().unwrap_or(cuts[0] + n);
        let removed = wrap_sub(g, &prims, a, b, n);
        let kept = wrap_sub(g, &prims, b, a + n, n);
        (TrimResult::Pieces(kept.into_iter().collect()), removed)
    } else {
        let inner: Vec<f64> = cuts.into_iter().filter(|c| *c > 1e-9 && *c < n - 1e-9).collect();
        let a = inner.iter().rev().find(|c| **c <= up).copied().unwrap_or(0.0);
        let b = inner.iter().find(|c| **c > up).copied().unwrap_or(n);
        let removed = sub_curve(g, &prims, a, b);
        let mut pieces = Vec::new();
        if a > 1e-9 {
            pieces.extend(sub_curve(g, &prims, 0.0, a));
        }
        if b < n - 1e-9 {
            pieces.extend(sub_curve(g, &prims, b, n));
        }
        (TrimResult::Pieces(pieces), removed)
    }
}

/// `sub_curve` for a closed curve with any `u0 < u1` (may be negative or past `n`).
fn wrap_sub(g: &Geom, prims: &[Prim], u0: f64, u1: f64, n: f64) -> Option<Geom> {
    let shift = (u0 / n).floor() * n;
    sub_curve(g, prims, u0 - shift, u1 - shift)
}

/// Extend the end of entity `i` nearest `at` to the next edge it meets.
pub fn extend(doc: &Document, i: usize, at: DVec3) -> Result<Geom, &'static str> {
    let g = &doc.entities[i].geom;
    if !is_curve(g) || is_closed(g) {
        return Err("선, 호, 열린 폴리선만 연장할 수 있습니다.");
    }
    let prims = geom::prims(g);
    let n = prims.len() as f64;
    let at_end = param_of(&prims, at) > n / 2.0;
    let tol = tolerance(doc);
    let reach = doc.bounds().map(|(lo, hi)| (hi - lo).length()).unwrap_or(1.0).max(1.0) * 4.0;
    let others: Vec<Prim> = doc
        .entities
        .iter()
        .enumerate()
        .filter(|(j, e)| *j != i && doc.is_visible(*j) && !matches!(e.geom, Geom::Text(_) | Geom::Point(_)))
        .flat_map(|(_, e)| geom::prims(&e.geom))
        .collect();

    // The primitive at the chosen end and its outward continuation.
    let end_prim = if at_end { prims[prims.len() - 1] } else { prims[0] };
    let new_end: DVec3 = match end_prim {
        Prim::Seg(a, b) => {
            let (from, dir) = if at_end { (b, (b - a).normalize_or_zero()) } else { (a, (a - b).normalize_or_zero()) };
            if dir == DVec3::ZERO {
                return Err("길이가 0인 선분은 연장할 수 없습니다.");
            }
            let ray = Prim::Seg(from, from + dir * reach);
            others
                .iter()
                .flat_map(|q| geom::intersect(&ray, q, tol))
                .filter(|x| (*x - from).dot(dir) > tol * 10.0)
                .min_by(|x, y| x.distance(from).total_cmp(&y.distance(from)))
                .ok_or("연장할 경계가 없습니다.")?
        }
        Prim::Arc { c, r, n: nrm, start, sweep } => {
            let full = Prim::Arc { c, r, n: nrm, start: 0.0, sweep: TAU };
            let end_ang = if at_end { start + sweep } else { start };
            // Moving forward along the travel direction at the end, backward at the start.
            let forward = (sweep >= 0.0) == at_end;
            let room = TAU - sweep.abs();
            others
                .iter()
                .flat_map(|q| geom::intersect(&full, q, tol))
                .map(|x| {
                    let a = angle_in_plane(c, nrm, x);
                    let off = if forward { (a - end_ang).rem_euclid(TAU) } else { (end_ang - a).rem_euclid(TAU) };
                    (off, x)
                })
                .filter(|(off, _)| *off > 1e-9 && *off < room - 1e-9)
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, x)| x)
                .ok_or("연장할 경계가 없습니다.")?
        }
    };

    Ok(match g {
        Geom::Line(a, b) => {
            if at_end {
                Geom::Line(*a, new_end)
            } else {
                Geom::Line(new_end, *b)
            }
        }
        Geom::Arc { center, radius, start, end, normal } => {
            let ang = angle_in_plane(*center, *normal, new_end);
            if at_end {
                Geom::Arc { center: *center, radius: *radius, start: *start, end: ang, normal: *normal }
            } else {
                Geom::Arc { center: *center, radius: *radius, start: ang, end: *end, normal: *normal }
            }
        }
        Geom::Polyline { verts, normal, closed } => {
            let mut v = verts.clone();
            match end_prim {
                Prim::Seg(..) => {
                    if at_end {
                        v.last_mut().unwrap().pos = new_end;
                    } else {
                        v[0].pos = new_end;
                    }
                }
                Prim::Arc { c, n: nrm, start, sweep, .. } => {
                    // Grow the end arc: new bulge from the longer sweep.
                    let a = angle_in_plane(c, nrm, new_end);
                    if at_end {
                        let k = v.len() - 2;
                        let off = if sweep >= 0.0 { (a - start).rem_euclid(TAU) } else { -(start - a).rem_euclid(TAU) };
                        v[k].bulge = (off / 4.0).tan();
                        v[k + 1].pos = new_end;
                    } else {
                        let end_a = start + sweep;
                        let off = if sweep >= 0.0 { (end_a - a).rem_euclid(TAU) } else { -(a - end_a).rem_euclid(TAU) };
                        v[0].bulge = (off / 4.0).tan();
                        v[0].pos = new_end;
                    }
                }
            }
            Geom::Polyline { verts: v, normal: *normal, closed: *closed }
        }
        _ => return Err("연장할 수 없는 객체입니다."),
    })
}

// ---------------------------------------------------------------------------
// Corners

/// The corner two lines make: their meeting point, the plane normal and,
/// for each line, the unit direction from the corner to the picked side
/// plus the far end on that side.
struct Corner {
    x: DVec3,
    n: DVec3,
    e: [DVec3; 2],
    far: [DVec3; 2],
}

fn line_of(g: &Geom) -> Option<(DVec3, DVec3)> {
    match g {
        Geom::Line(a, b) => Some((*a, *b)),
        _ => None,
    }
}

fn corner(l1: (DVec3, DVec3), p1: DVec3, l2: (DVec3, DVec3), p2: DVec3) -> Result<Corner, &'static str> {
    let d1 = (l1.1 - l1.0).normalize_or_zero();
    let d2 = (l2.1 - l2.0).normalize_or_zero();
    let n = d1.cross(d2);
    if n.length() < 1e-9 {
        return Err("두 선이 평행합니다.");
    }
    let n = n.normalize();
    // Closest points of the two infinite lines.
    let w = l1.0 - l2.0;
    let (a, b, c, d, e) = (d1.dot(d1), d1.dot(d2), d2.dot(d2), d1.dot(w), d2.dot(w));
    let den = a * c - b * b;
    let s = (b * e - c * d) / den;
    let t = (a * e - b * d) / den;
    let x1 = l1.0 + d1 * s;
    let x2 = l2.0 + d2 * t;
    let size = (l1.1 - l1.0).length().max((l2.1 - l2.0).length());
    if x1.distance(x2) > size * 1e-6 {
        return Err("두 선이 같은 평면에 있지 않습니다.");
    }
    let x = (x1 + x2) * 0.5;
    let side = |l: (DVec3, DVec3), d: DVec3, p: DVec3| {
        let e = if (p - x).dot(d) >= 0.0 { d } else { -d };
        let far = if (l.0 - x).dot(e) >= (l.1 - x).dot(e) { l.0 } else { l.1 };
        (e, far)
    };
    let (e1, f1) = side(l1, d1, p1);
    let (e2, f2) = side(l2, d2, p2);
    Ok(Corner { x, n, e: [e1, e2], far: [f1, f2] })
}

/// Result of a fillet or chamfer: both lines and the new connecting piece.
pub struct CornerEdit {
    pub first: Geom,
    /// None when both picks were on one polyline (`first` is all of it).
    pub second: Option<Geom>,
    pub joint: Option<Geom>,
}

/// How to treat a corner: round it with a radius, or cut it with two distances.
#[derive(Clone, Copy)]
pub enum CornerKind {
    Round(f64),
    Cut(f64, f64),
}

/// Fillet or chamfer the vertex between two adjacent straight segments of
/// one polyline, picked at `p1` and `p2`.
pub fn corner_poly(doc: &Document, i: usize, p1: DVec3, p2: DVec3, kind: CornerKind) -> Result<CornerEdit, &'static str> {
    let Geom::Polyline { verts, normal, closed } = &doc.entities[i].geom else { return Err("폴리선이 아닙니다.") };
    let prims = geom::prims(&doc.entities[i].geom);
    let n = verts.len();
    let seg = |p: DVec3| (param_of(&prims, p).floor() as usize).min(prims.len().saturating_sub(1));
    let (k1, k2) = (seg(p1), seg(p2));
    // Segment s runs from vertex s to s+1; s and s+1 share vertex s+1.
    let (s, first_is_a) = if (k1 + 1) % n == k2 && (*closed || k1 + 1 < n) {
        (k1, true)
    } else if (k2 + 1) % n == k1 && (*closed || k2 + 1 < n) {
        (k2, false)
    } else {
        return Err("폴리선의 이웃한 두 변을 선택하세요.");
    };
    let (ia, iv, ib) = (s, (s + 1) % n, (s + 2) % n);
    if verts[ia].bulge != 0.0 || verts[iv].bulge != 0.0 {
        return Err("곧은 변끼리만 처리할 수 있습니다.");
    }
    let (a, v, b) = (verts[ia].pos, verts[iv].pos, verts[ib].pos);
    let (ea, eb) = ((a - v).normalize_or_zero(), (b - v).normalize_or_zero());
    let half = ea.angle_between(eb) / 2.0;
    if half < 1e-9 {
        return Err("두 변이 겹칩니다.");
    }
    let (da, db, bulge) = match kind {
        CornerKind::Round(r) if r <= 0.0 => return Err("반지름을 먼저 지정하세요 (R)."),
        CornerKind::Round(r) => {
            let t = r / half.tan();
            let turn = (v - a).cross(b - v).dot(*normal);
            let sweep = std::f64::consts::PI - 2.0 * half;
            (t, t, (sweep / 4.0).tan() * turn.signum())
        }
        CornerKind::Cut(d1, d2) => {
            if d1 <= 0.0 && d2 <= 0.0 {
                return Err("모따기 거리를 먼저 지정하세요 (D).");
            }
            if first_is_a { (d1, d2, 0.0) } else { (d2, d1, 0.0) }
        }
    };
    if a.distance(v) < da - 1e-9 || b.distance(v) < db - 1e-9 {
        return Err("값이 변의 길이보다 큽니다.");
    }
    let mut out = verts.clone();
    let ta = PolyVertex { pos: v + ea * da, bulge };
    let tb = PolyVertex { pos: v + eb * db, bulge: 0.0 };
    out[iv] = ta;
    out.insert(iv + 1, tb);
    Ok(CornerEdit { first: Geom::Polyline { verts: out, normal: *normal, closed: *closed }, second: None, joint: None })
}

/// Round the corner between lines `i` and `j` with radius `r`
/// (0 = make them meet). `p1`, `p2` are the picked points: the sides kept.
pub fn fillet(doc: &Document, i: usize, p1: DVec3, j: usize, p2: DVec3, r: f64, prefer_normal: DVec3) -> Result<CornerEdit, &'static str> {
    let (l1, l2) = lines(doc, i, j)?;
    let c = corner(l1, p1, l2, p2)?;
    if r <= 0.0 {
        return Ok(CornerEdit { first: Geom::Line(c.x, c.far[0]), second: Some(Geom::Line(c.x, c.far[1])), joint: None });
    }
    let half = c.e[0].angle_between(c.e[1]) / 2.0;
    let t = r / half.tan();
    let t1 = c.x + c.e[0] * t;
    let t2 = c.x + c.e[1] * t;
    if (c.far[0] - c.x).dot(c.e[0]) < t - 1e-9 || (c.far[1] - c.x).dot(c.e[1]) < t - 1e-9 {
        return Err("반지름이 너무 큽니다.");
    }
    let bis = (c.e[0] + c.e[1]).normalize();
    let center = c.x + bis * (r / half.sin());
    let mid = center + (c.x - center).normalize() * r;
    let n = if c.n.dot(prefer_normal) < 0.0 { -c.n } else { c.n };
    let arc = geom::arc_3p(t1, mid, t2, n).ok_or("모깎기 호를 만들 수 없습니다.")?;
    Ok(CornerEdit { first: Geom::Line(t1, c.far[0]), second: Some(Geom::Line(t2, c.far[1])), joint: Some(arc) })
}

/// Bevel the corner between lines `i` and `j`, `d1` along the first and `d2` along the second.
pub fn chamfer(doc: &Document, i: usize, p1: DVec3, j: usize, p2: DVec3, d1: f64, d2: f64) -> Result<CornerEdit, &'static str> {
    let (l1, l2) = lines(doc, i, j)?;
    let c = corner(l1, p1, l2, p2)?;
    if (c.far[0] - c.x).dot(c.e[0]) < d1 - 1e-9 || (c.far[1] - c.x).dot(c.e[1]) < d2 - 1e-9 {
        return Err("모따기 거리가 선보다 깁니다.");
    }
    let a = c.x + c.e[0] * d1;
    let b = c.x + c.e[1] * d2;
    let joint = (a.distance(b) > 1e-12).then_some(Geom::Line(a, b));
    Ok(CornerEdit { first: Geom::Line(a, c.far[0]), second: Some(Geom::Line(b, c.far[1])), joint })
}

fn lines(doc: &Document, i: usize, j: usize) -> Result<((DVec3, DVec3), (DVec3, DVec3)), &'static str> {
    if i == j {
        return Err("서로 다른 두 선을 선택하세요.");
    }
    match (line_of(&doc.entities[i].geom), line_of(&doc.entities[j].geom)) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err("선(LINE)끼리만 처리할 수 있습니다."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{EntColor, Entity};

    fn doc_of(gs: Vec<Geom>) -> Document {
        let mut d = Document::default();
        for g in gs {
            d.entities.push(Entity::new(0, EntColor::ByLayer, g));
        }
        d
    }
    fn v(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    #[test]
    fn trims_construction_lines_into_rays_and_lines() {
        let xl = Geom::XLine { base: v(0., 0.), dir: DVec3::X, ray: false };
        let d = doc_of(vec![xl, Geom::Line(v(3., -1.), v(3., 1.)), Geom::Line(v(7., -1.), v(7., 1.))]);
        // Cutting off the left: a ray from 3 going right.
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(-50., 0.)) else { panic!() };
        assert_eq!(p.len(), 1);
        let Geom::XLine { base, dir, ray: true } = p[0] else { panic!("{:?}", p[0]) };
        assert!(base.distance(v(3., 0.)) < 1e-6 && dir.distance(DVec3::X) < 1e-12);
        // Cutting out the middle: two rays pointing away.
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(5., 0.)) else { panic!() };
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|g| matches!(g, Geom::XLine { ray: true, .. })));
        // A ray cut between the two lines leaves a ray and a line.
        let ray = Geom::XLine { base: v(3., 0.), dir: DVec3::X, ray: true };
        let d = doc_of(vec![ray, Geom::Line(v(7., -1.), v(7., 1.)), Geom::Line(v(9., -1.), v(9., 1.))]);
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(8., 0.)) else { panic!() };
        assert!(p.iter().any(|g| matches!(g, Geom::Line(a, b) if a.distance(v(3., 0.)) < 1e-6 && b.distance(v(7., 0.)) < 1e-6)));
        assert!(p.iter().any(|g| matches!(g, Geom::XLine { base, ray: true, .. } if base.distance(v(9., 0.)) < 1e-6)));
    }

    #[test]
    fn trims_middle_of_line() {
        // Horizontal line crossed by two verticals at x = 3 and x = 7.
        let d = doc_of(vec![Geom::Line(v(0., 0.), v(10., 0.)), Geom::Line(v(3., -1.), v(3., 1.)), Geom::Line(v(7., -1.), v(7., 1.))]);
        let (TrimResult::Pieces(p), Some(Geom::Line(ra, rb))) = trim(&d, 0, v(5., 0.)) else { panic!() };
        assert_eq!(p.len(), 2);
        assert!(ra.distance(v(3., 0.)) < 1e-9 && rb.distance(v(7., 0.)) < 1e-9);
        // End piece: only one remains.
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(9., 0.)) else { panic!() };
        assert_eq!(p.len(), 1);
        let Geom::Line(a, b) = p[0] else { panic!() };
        assert!(a.distance(v(0., 0.)) < 1e-9 && b.distance(v(7., 0.)) < 1e-9);
    }

    #[test]
    fn trims_circle_into_arc() {
        let d = doc_of(vec![
            Geom::Circle { center: v(0., 0.), radius: 5.0, normal: DVec3::Z },
            Geom::Line(v(-10., 0.), v(10., 0.)),
        ]);
        // Click the top half: the bottom half stays.
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(0., 5.)) else { panic!() };
        let Geom::Arc { start, end, .. } = p[0] else { panic!("{:?}", p) };
        assert!((start.rem_euclid(TAU) - std::f64::consts::PI).abs() < 1e-9, "{start}");
        assert!((end.rem_euclid(TAU)).abs() < 1e-9 || (end.rem_euclid(TAU) - TAU).abs() < 1e-9, "{end}");
    }

    #[test]
    fn trims_polyline_through_arc_segment() {
        // Open polyline: straight, then a half circle bulge.
        let pl = Geom::Polyline {
            verts: vec![PolyVertex { pos: v(0., 0.), bulge: 0.0 }, PolyVertex { pos: v(10., 0.), bulge: 1.0 }, PolyVertex { pos: v(10., 10.), bulge: 0.0 }],
            normal: DVec3::Z,
            closed: false,
        };
        let d = doc_of(vec![pl, Geom::Line(v(5., -1.), v(5., 1.))]);
        let (TrimResult::Pieces(p), _) = trim(&d, 0, v(1., 0.)) else { panic!() };
        let Geom::Polyline { verts, .. } = &p[0] else { panic!() };
        assert!(verts[0].pos.distance(v(5., 0.)) < 1e-9);
        assert_eq!(verts.len(), 3);
        assert!((verts[1].bulge - 1.0).abs() < 1e-9);
    }

    #[test]
    fn extends_line_to_boundary() {
        let d = doc_of(vec![Geom::Line(v(0., 0.), v(5., 0.)), Geom::Line(v(8., -1.), v(8., 1.))]);
        let Ok(Geom::Line(a, b)) = extend(&d, 0, v(4., 0.)) else { panic!() };
        assert!(a.distance(v(0., 0.)) < 1e-9 && b.distance(v(8., 0.)) < 1e-9);
        assert!(extend(&d, 0, v(1., 0.)).is_err(), "nothing beyond the start");
    }

    #[test]
    fn fillets_and_chamfers_a_corner() {
        let d = doc_of(vec![Geom::Line(v(0., 0.), v(10., 0.)), Geom::Line(v(12., -2.), v(12., 10.))]);
        let f = fillet(&d, 0, v(2., 0.), 1, v(12., 8.), 2.0, DVec3::Z).unwrap();
        let (Geom::Line(a, _), Some(Geom::Line(b, _))) = (&f.first, &f.second) else { panic!() };
        assert!(a.distance(v(10., 0.)) < 1e-9, "{a}");
        assert!(b.distance(v(12., 2.)) < 1e-9, "{b}");
        let Some(Geom::Arc { center, radius, .. }) = f.joint else { panic!() };
        assert!(center.distance(v(10., 2.)) < 1e-9 && (radius - 2.0).abs() < 1e-9);
        // Radius 0: the lines meet exactly.
        let f = fillet(&d, 0, v(2., 0.), 1, v(12., 8.), 0.0, DVec3::Z).unwrap();
        assert!(matches!(f.first, Geom::Line(a, _) if a.distance(v(12., 0.)) < 1e-9));
        let c = chamfer(&d, 0, v(2., 0.), 1, v(12., 8.), 1.0, 2.0).unwrap();
        assert!(matches!(c.joint, Some(Geom::Line(a, b)) if a.distance(v(11., 0.)) < 1e-9 && b.distance(v(12., 2.)) < 1e-9));
    }

    #[test]
    fn rounds_a_rectangle_corner() {
        let rect = crate::geom::rect_corners(v(0., 0.), v(10., 6.), DVec3::Z);
        let pl = Geom::Polyline { verts: rect.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal: DVec3::Z, closed: true };
        let d = doc_of(vec![pl]);
        // Bottom edge and right edge meet at (10, 0).
        let r = corner_poly(&d, 0, v(5., 0.), v(10., 3.), CornerKind::Round(2.0)).unwrap();
        let Geom::Polyline { verts, closed, .. } = &r.first else { panic!() };
        assert!(*closed);
        assert_eq!(verts.len(), 5);
        let k = verts.iter().position(|q| q.pos.distance(v(8., 0.)) < 1e-9).expect("tangent point on bottom edge");
        assert!((verts[k].bulge - (std::f64::consts::FRAC_PI_2 / 4.0).tan()).abs() < 1e-9, "left turn, quarter arc");
        assert!(verts[k + 1].pos.distance(v(10., 2.)) < 1e-9);
    }
}
