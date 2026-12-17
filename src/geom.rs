//! Geometry: tessellation for display, exact primitives for snapping and
//! intersection, affine transforms, grips, offset and extrusion.

use crate::doc::{Ellipse, Geom, MeshFace, PolyVertex, Spline, ocs_axes, point_on_circle};
use glam::{DMat3, DMat4, DVec2, DVec3};
use std::f64::consts::TAU;

/// Chord segments for a full circle. Arcs use a share of this.
pub const CIRCLE_SEGMENTS: usize = 128;

fn arc_segments(sweep: f64) -> usize {
    ((sweep.abs() / TAU) * CIRCLE_SEGMENTS as f64).ceil().max(2.0) as usize
}

pub fn ellipse_points(e: &Ellipse) -> Vec<DVec3> {
    let sweep = e.sweep();
    let n = arc_segments(sweep).max(8);
    (0..=n).map(|i| e.point(e.start + sweep * i as f64 / n as f64)).collect()
}

/// Points along a NURBS curve (de Boor). Falls back to the fit points or
/// the control polygon when the knot vector does not fit.
pub fn spline_points(s: &Spline) -> Vec<DVec3> {
    if s.ctrl.len() < 2
        && let Some((degree, knots, ctrl)) = interpolate(&s.fit, s.closed)
    {
        return spline_points(&Spline { degree, knots, ctrl, weights: Vec::new(), fit: Vec::new(), closed: false });
    }
    let p = s.degree.max(1);
    let n = s.ctrl.len();
    if n < 2 || s.knots.len() != n + p + 1 {
        let mut pts = if s.ctrl.len() >= 2 { s.ctrl.clone() } else { s.fit.clone() };
        if s.closed && pts.len() > 2 {
            pts.push(pts[0]);
        }
        return pts;
    }
    let w = |i: usize| s.weights.get(i).copied().filter(|w| *w > 0.0).unwrap_or(1.0);
    let k = &s.knots;
    let (lo, hi) = (k[p], k[n]);
    if hi - lo <= 1e-300 {
        return s.ctrl.clone();
    }
    let spans = (p..n).filter(|&i| k[i + 1] > k[i]).count().max(1);
    let samples = (spans * 16).clamp(32, 4000);
    let eval = |u: f64| -> DVec3 {
        // Span index with k[i] <= u < k[i+1].
        let mut i = p;
        while i < n - 1 && u >= k[i + 1] {
            i += 1;
        }
        let mut d: Vec<(DVec3, f64)> = (0..=p).map(|j| (s.ctrl[i - p + j] * w(i - p + j), w(i - p + j))).collect();
        for r in 1..=p {
            for j in (r..=p).rev() {
                let idx = i - p + j;
                let den = k[idx + p - r + 1] - k[idx];
                let a = if den.abs() < 1e-300 { 0.0 } else { (u - k[idx]) / den };
                d[j] = (d[j - 1].0 * (1.0 - a) + d[j].0 * a, d[j - 1].1 * (1.0 - a) + d[j].1 * a);
            }
        }
        d[p].0 / d[p].1
    };
    (0..=samples).map(|j| eval(lo + (hi - lo) * j as f64 / samples as f64)).collect()
}

/// Fit points past this many draw as the polygon through them (the
/// interpolation solves a dense system).
const MAX_FIT: usize = 400;

/// The clamped B-spline (degree up to 3) passing through `fit`,
/// parameterised by chord length with averaged knots (The NURBS Book,
/// A9.1): (degree, knots, control points). `None` for fewer than two
/// distinct points or too many.
pub fn interpolate(fit: &[DVec3], closed: bool) -> Option<(usize, Vec<f64>, Vec<DVec3>)> {
    let mut q: Vec<DVec3> = fit.to_vec();
    q.dedup_by(|a, b| a.distance(*b) < 1e-12);
    if closed && q.len() > 2 && q[0].distance(*q.last().unwrap()) > 1e-12 {
        q.push(q[0]);
    }
    let m = q.len();
    if !(2..=MAX_FIT).contains(&m) {
        return None;
    }
    let p = (m - 1).min(3);
    let total: f64 = q.windows(2).map(|w| w[0].distance(w[1])).sum();
    if total <= 0.0 {
        return None;
    }
    let mut u = vec![0.0; m];
    for k in 1..m {
        u[k] = u[k - 1] + q[k].distance(q[k - 1]) / total;
    }
    u[m - 1] = 1.0;
    let mut knots = vec![0.0; p + 1];
    for j in 1..m - p {
        knots.push(u[j..j + p].iter().sum::<f64>() / p as f64);
    }
    knots.extend(std::iter::repeat_n(1.0, p + 1));
    // N * P = Q, one row per fit point.
    let mut a = vec![vec![0.0; m]; m];
    for k in 0..m {
        let span = find_span(m - 1, p, u[k], &knots);
        for (j, v) in basis(span, u[k], p, &knots).into_iter().enumerate() {
            a[k][span - p + j] = v;
        }
    }
    let mut b = q.clone();
    for col in 0..m {
        let piv = (col..m).max_by(|x, y| a[*x][col].abs().total_cmp(&a[*y][col].abs()))?;
        if a[piv][col].abs() < 1e-14 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        for r in col + 1..m {
            let f = a[r][col] / a[col][col];
            if f != 0.0 {
                let (top, rest) = a.split_at_mut(r);
                for (x, y) in rest[0][col..].iter_mut().zip(&top[col][col..]) {
                    *x -= f * y;
                }
                b[r] = b[r] - b[col] * f;
            }
        }
    }
    let mut ctrl = vec![DVec3::ZERO; m];
    for r in (0..m).rev() {
        let mut v = b[r];
        for c in r + 1..m {
            v -= ctrl[c] * a[r][c];
        }
        ctrl[r] = v / a[r][r];
    }
    Some((p, knots, ctrl))
}

/// Knot span holding `u` for control points 0..=n.
fn find_span(n: usize, p: usize, u: f64, k: &[f64]) -> usize {
    if u >= k[n + 1] {
        return n;
    }
    let mut i = p;
    while i < n && u >= k[i + 1] {
        i += 1;
    }
    i
}

/// The p + 1 basis functions that are non-zero at `u` in `span`.
fn basis(span: usize, u: f64, p: usize, k: &[f64]) -> Vec<f64> {
    let mut n = vec![0.0; p + 1];
    let mut left = vec![0.0; p + 1];
    let mut right = vec![0.0; p + 1];
    n[0] = 1.0;
    for j in 1..=p {
        left[j] = u - k[span + 1 - j];
        right[j] = k[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            let den = right[r + 1] + left[j - r];
            let t = if den.abs() < 1e-300 { 0.0 } else { n[r] / den };
            n[r] = saved + right[r + 1] * t;
            saved = left[j - r] * t;
        }
        n[j] = saved;
    }
    n
}

/// Counter-clockwise sweep from `start` to `end`, in (0, TAU].
pub fn ccw_sweep(start: f64, end: f64) -> f64 {
    let s = (end - start).rem_euclid(TAU);
    if s <= 1e-12 { TAU } else { s }
}

pub fn circle_points(center: DVec3, radius: f64, normal: DVec3) -> Vec<DVec3> {
    (0..=CIRCLE_SEGMENTS)
        .map(|i| point_on_circle(center, radius, normal, TAU * i as f64 / CIRCLE_SEGMENTS as f64))
        .collect()
}

pub fn arc_points(center: DVec3, radius: f64, start: f64, end: f64, normal: DVec3) -> Vec<DVec3> {
    let sweep = ccw_sweep(start, end);
    let n = arc_segments(sweep);
    (0..=n)
        .map(|i| point_on_circle(center, radius, normal, start + sweep * i as f64 / n as f64))
        .collect()
}

/// The arc a bulged polyline segment a -> b makes, as
/// (centre, radius, start angle, signed sweep) in the plane of `normal`.
pub fn bulge_arc(a: DVec3, b: DVec3, bulge: f64, normal: DVec3) -> Option<(DVec3, f64, f64, f64)> {
    let (ax, ay) = ocs_axes(normal);
    let pa = DVec2::new(a.dot(ax), a.dot(ay));
    let pb = DVec2::new(b.dot(ax), b.dot(ay));
    let chord = pb - pa;
    let len = chord.length();
    if len < 1e-12 || bulge.abs() < 1e-12 {
        return None;
    }
    let theta = 4.0 * bulge.atan(); // signed included angle
    let radius = len / (2.0 * (theta / 2.0).sin());
    let mid = (pa + pb) * 0.5;
    let perp = DVec2::new(-chord.y, chord.x) / len;
    let c = mid + perp * radius * (theta / 2.0).cos();
    let start = (pa - c).y.atan2((pa - c).x);
    let elev = a - ax * pa.x - ay * pa.y;
    Some((elev + ax * c.x + ay * c.y, (pa - c).length(), start, theta))
}

/// Points along a polyline with bulge arcs expanded into chords, and for
/// each point whether it is an original vertex (a corner).
pub fn polyline_points_marked(verts: &[PolyVertex], normal: DVec3, closed: bool) -> Vec<(DVec3, bool)> {
    let mut out = Vec::new();
    if verts.is_empty() {
        return out;
    }
    let seg_count = if closed { verts.len() } else { verts.len() - 1 };
    out.push((verts[0].pos, true));
    for i in 0..seg_count {
        let a = verts[i];
        let b = verts[(i + 1) % verts.len()];
        match bulge_arc(a.pos, b.pos, a.bulge, normal) {
            None => out.push((b.pos, true)),
            Some((c, r, start, sweep)) => {
                let n = arc_segments(sweep);
                for k in 1..n {
                    out.push((point_on_circle(c, r, normal, start + sweep * k as f64 / n as f64), false));
                }
                out.push((b.pos, true));
            }
        }
    }
    out
}

pub fn polyline_points(verts: &[PolyVertex], normal: DVec3, closed: bool) -> Vec<DVec3> {
    polyline_points_marked(verts, normal, closed).into_iter().map(|(p, _)| p).collect()
}

/// How far construction lines and rays are drawn from their base point:
/// past any drawing, yet small enough for the GPU's precision.
pub const XLINE_REACH: f64 = 1e8;

/// The finite stand-in for a construction line or ray.
pub fn xline_ends(base: DVec3, dir: DVec3, ray: bool) -> (DVec3, DVec3) {
    let d = dir.normalize_or(DVec3::X) * XLINE_REACH;
    (if ray { base } else { base - d }, base + d)
}

/// A polygon's points with the first repeated at the end.
fn closed_ring(mut pts: Vec<DVec3>) -> Vec<DVec3> {
    if let Some(&f) = pts.first() {
        pts.push(f);
    }
    pts
}

/// Line strips that draw `g`.
pub fn strips(g: &Geom) -> Vec<Vec<DVec3>> {
    match g {
        Geom::Point(_) => Vec::new(),
        Geom::Viewport(v) => vec![closed_ring(v.outline())],
        Geom::Image(img) => vec![closed_ring(img.outline())],
        Geom::Wipeout(pts) => vec![closed_ring(pts.clone())],
        Geom::Tolerance(t) => crate::tolerance::layout(t).strokes,
        Geom::Solid(s) => s.mesh.edges.clone(),
        Geom::Line(a, b) => vec![vec![*a, *b]],
        Geom::XLine { base, dir, ray } => {
            let (a, b) = xline_ends(*base, *dir, *ray);
            vec![vec![a, b]]
        }
        Geom::Circle { center, radius, normal } => vec![circle_points(*center, *radius, *normal)],
        Geom::Arc { center, radius, start, end, normal } => {
            vec![arc_points(*center, *radius, *start, *end, *normal)]
        }
        Geom::Polyline { verts, normal, closed } => vec![polyline_points(verts, *normal, *closed)],
        Geom::Mesh(faces) => {
            let mut out = Vec::new();
            for f in faces {
                let n = if f.is_triangle() { 3 } else { 4 };
                for i in 0..n {
                    let hidden_bit = if n == 3 && i == 2 { 3 } else { i };
                    if f.hidden & (1 << hidden_bit) == 0 {
                        out.push(vec![f.pts[i], f.pts[(i + 1) % n]]);
                    }
                }
            }
            out
        }
        Geom::Text(t) => crate::text::layout(t).strokes,
        Geom::AttDef(a) => crate::text::layout(&a.tag_text()).strokes,
        Geom::Ellipse(e) => vec![ellipse_points(e)],
        Geom::Spline(sp) => vec![spline_points(sp)],
        Geom::Hatch(h) => crate::hatch::layout(h).strokes,
        Geom::Dim(d) => crate::dim::layout(d).strokes,
        Geom::Insert(ins) => crate::block::leaves(ins).iter().flat_map(|l| strips(&l.geom)).collect(),
    }
}

/// Triangles for filled geometry.
pub fn face_tris(g: &Geom) -> Vec<[DVec3; 3]> {
    match g {
        Geom::Mesh(faces) => faces
            .iter()
            .flat_map(|f| {
                let mut t = vec![[f.pts[0], f.pts[1], f.pts[2]]];
                if !f.is_triangle() {
                    t.push([f.pts[0], f.pts[2], f.pts[3]]);
                }
                t
            })
            .collect(),
        Geom::Solid(s) => s.mesh.tris.iter().map(|t| t.map(|i| s.mesh.pos[i as usize])).collect(),
        Geom::Insert(ins) => crate::block::leaves(ins).iter().flat_map(|l| face_tris(&l.geom)).collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Exact primitives

#[derive(Clone, Copy, Debug)]
pub enum Prim {
    Seg(DVec3, DVec3),
    /// Arc (full circle when sweep == TAU), counter-clockwise about `n`.
    Arc { c: DVec3, r: f64, n: DVec3, start: f64, sweep: f64 },
}

impl Prim {
    pub fn arc_point(&self, t: f64) -> DVec3 {
        match *self {
            Prim::Seg(a, b) => a.lerp(b, t),
            Prim::Arc { c, r, n, start, sweep } => point_on_circle(c, r, n, start + sweep * t),
        }
    }

    fn contains_angle(&self, ang: f64) -> bool {
        match *self {
            Prim::Arc { start, sweep, .. } => sweep >= TAU - 1e-9 || (ang - start).rem_euclid(TAU) <= sweep + 1e-9,
            _ => true,
        }
    }
}

pub fn prims(g: &Geom) -> Vec<Prim> {
    match g {
        Geom::Point(_) => Vec::new(),
        Geom::Image(_) | Geom::Wipeout(_) | Geom::Viewport(_) => strips(g).iter().flat_map(|s| s.windows(2).map(|w| Prim::Seg(w[0], w[1])).collect::<Vec<_>>()).collect(),
        Geom::Line(a, b) => vec![Prim::Seg(*a, *b)],
        Geom::XLine { base, dir, ray } => {
            let (a, b) = xline_ends(*base, *dir, *ray);
            vec![Prim::Seg(a, b)]
        }
        Geom::Circle { center, radius, normal } => {
            vec![Prim::Arc { c: *center, r: *radius, n: normal.normalize_or(DVec3::Z), start: 0.0, sweep: TAU }]
        }
        Geom::Arc { center, radius, start, end, normal } => vec![Prim::Arc {
            c: *center,
            r: *radius,
            n: normal.normalize_or(DVec3::Z),
            start: *start,
            sweep: ccw_sweep(*start, *end),
        }],
        Geom::Polyline { verts, normal, closed } => {
            let n = normal.normalize_or(DVec3::Z);
            let count = if *closed { verts.len() } else { verts.len().saturating_sub(1) };
            (0..count)
                .map(|i| {
                    let (a, b) = (verts[i], verts[(i + 1) % verts.len()]);
                    match bulge_arc(a.pos, b.pos, a.bulge, n) {
                        None => Prim::Seg(a.pos, b.pos),
                        Some((c, r, start, sweep)) if sweep > 0.0 => Prim::Arc { c, r, n, start, sweep },
                        // Clockwise arc: same arc, traversed from its other end.
                        Some((c, r, start, sweep)) => Prim::Arc { c, r, n, start: start + sweep, sweep: -sweep },
                    }
                })
                .collect()
        }
        Geom::Mesh(_) => strips(g).into_iter().map(|s| Prim::Seg(s[0], s[1])).collect(),
        Geom::Text(_) | Geom::AttDef(_) | Geom::Hatch(_) | Geom::Dim(_) | Geom::Tolerance(_) => Vec::new(),
        Geom::Solid(s) => s.mesh.edges.iter().flat_map(|e| e.windows(2).map(|w| Prim::Seg(w[0], w[1])).collect::<Vec<_>>()).collect(),
        Geom::Insert(ins) => crate::block::leaves(ins).iter().flat_map(|l| prims(&l.geom)).collect(),
        Geom::Ellipse(_) | Geom::Spline(_) => strips(g).iter().flat_map(|s| s.windows(2).map(|w| Prim::Seg(w[0], w[1])).collect::<Vec<_>>()).collect(),
    }
}

fn plane_coords(p: DVec3, c: DVec3, n: DVec3) -> DVec2 {
    let (ax, ay) = ocs_axes(n);
    DVec2::new((p - c).dot(ax), (p - c).dot(ay))
}

/// Intersection points of two primitives (coplanar cases and line/plane).
pub fn intersect(p: &Prim, q: &Prim, tol: f64) -> Vec<DVec3> {
    match (p, q) {
        (Prim::Seg(a, b), Prim::Seg(c, d)) => seg_seg(*a, *b, *c, *d, tol).into_iter().collect(),
        (Prim::Seg(a, b), arc @ Prim::Arc { .. }) | (arc @ Prim::Arc { .. }, Prim::Seg(a, b)) => seg_arc(*a, *b, arc, tol),
        (a1 @ Prim::Arc { .. }, a2 @ Prim::Arc { .. }) => arc_arc(a1, a2, tol),
    }
}

fn seg_seg(a: DVec3, b: DVec3, c: DVec3, d: DVec3, tol: f64) -> Option<DVec3> {
    let (u, v, w) = (b - a, d - c, a - c);
    let (uu, uv, vv, uw, vw) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
    let den = uu * vv - uv * uv;
    if den.abs() < 1e-18 * uu.max(1e-30) * vv.max(1e-30) {
        return None; // parallel
    }
    let s = (uv * vw - vv * uw) / den;
    let t = (uu * vw - uv * uw) / den;
    let eps = 1e-9;
    if !(-eps..=1.0 + eps).contains(&s) || !(-eps..=1.0 + eps).contains(&t) {
        return None;
    }
    let p1 = a + u * s;
    let p2 = c + v * t;
    (p1.distance(p2) <= tol).then_some((p1 + p2) * 0.5)
}

fn seg_arc(a: DVec3, b: DVec3, arc: &Prim, tol: f64) -> Vec<DVec3> {
    let Prim::Arc { c, r, n, .. } = *arc else { return Vec::new() };
    let (da, db) = ((a - c).dot(n), (b - c).dot(n));
    let mut out = Vec::new();
    if da.abs() <= tol && db.abs() <= tol {
        // Coplanar: 2D line/circle.
        let (pa, pb) = (plane_coords(a, c, n), plane_coords(b, c, n));
        let d = pb - pa;
        let (qa, qb, qc) = (d.dot(d), 2.0 * pa.dot(d), pa.dot(pa) - r * r);
        let disc = qb * qb - 4.0 * qa * qc;
        if qa < 1e-30 || disc < 0.0 {
            return out;
        }
        let sq = disc.sqrt();
        for t in [(-qb - sq) / (2.0 * qa), (-qb + sq) / (2.0 * qa)] {
            if (-1e-9..=1.0 + 1e-9).contains(&t) {
                let p2 = pa + d * t;
                if arc.contains_angle(p2.y.atan2(p2.x)) {
                    out.push(a.lerp(b, t));
                }
            }
            if sq < 1e-12 {
                break;
            }
        }
    } else if (da > 0.0) != (db > 0.0) {
        // Crosses the arc's plane once.
        let t = da / (da - db);
        let p = a.lerp(b, t);
        let p2 = plane_coords(p, c, n);
        if (p2.length() - r).abs() <= tol && arc.contains_angle(p2.y.atan2(p2.x)) {
            out.push(p);
        }
    }
    out
}

fn arc_arc(p: &Prim, q: &Prim, tol: f64) -> Vec<DVec3> {
    let (Prim::Arc { c: c1, r: r1, n: n1, .. }, Prim::Arc { c: c2, r: r2, n: n2, .. }) = (*p, *q) else {
        return Vec::new();
    };
    if n1.cross(n2).length() > 1e-9 || (c2 - c1).dot(n1).abs() > tol {
        return Vec::new();
    }
    let p2 = plane_coords(c2, c1, n1);
    let d = p2.length();
    if d < 1e-12 || d > r1 + r2 + tol || d < (r1 - r2).abs() - tol {
        return Vec::new();
    }
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let h = (r1 * r1 - a * a).max(0.0).sqrt();
    let base = p2 * (a / d);
    let perp = DVec2::new(-p2.y, p2.x) / d;
    let (ax, ay) = ocs_axes(n1);
    let mut out = Vec::new();
    for s in [1.0, -1.0] {
        let x = base + perp * h * s;
        let world = c1 + ax * x.x + ay * x.y;
        let q2 = plane_coords(world, c2, n1);
        if p.contains_angle(x.y.atan2(x.x)) && q.contains_angle(q2.y.atan2(q2.x)) {
            out.push(world);
        }
        if h < 1e-12 {
            break;
        }
    }
    out
}

/// Foot of the perpendicular from `from` onto the primitive, if it lies on it.
pub fn perpendicular(p: &Prim, from: DVec3) -> Option<DVec3> {
    match *p {
        Prim::Seg(a, b) => {
            let d = b - a;
            let t = (from - a).dot(d) / d.length_squared().max(1e-30);
            (-1e-9..=1.0 + 1e-9).contains(&t).then(|| a + d * t)
        }
        Prim::Arc { c, r, n, .. } => {
            let q = plane_coords(from, c, n);
            if q.length() < 1e-12 {
                return None;
            }
            let ang = q.y.atan2(q.x);
            p.contains_angle(ang).then(|| point_on_circle(c, r, n, ang))
        }
    }
}

/// Circle through three points: (centre, radius, normal oriented so that
/// a -> b -> c runs counter-clockwise).
pub fn circle_3p(a: DVec3, b: DVec3, c: DVec3) -> Option<(DVec3, f64, DVec3)> {
    let ab = b - a;
    let ac = c - a;
    let n = ab.cross(ac);
    let n2 = n.length_squared();
    if n2 < 1e-24 * ab.length_squared().max(1.0) * ac.length_squared().max(1.0) {
        return None;
    }
    let center = a + (n.cross(ab) * ac.length_squared() + ac.cross(n) * ab.length_squared()) / (2.0 * n2);
    Some((center, (a - center).length(), n.normalize()))
}

pub fn angle_in_plane(center: DVec3, normal: DVec3, p: DVec3) -> f64 {
    let q = plane_coords(p, center, normal);
    q.y.atan2(q.x)
}

/// Arc from `a` through `b` to `c`. When the three points' own orientation
/// disagrees with `prefer_normal`, the normal is flipped and the angles
/// follow so the arc reads naturally in that plane.
pub fn arc_3p(a: DVec3, b: DVec3, c: DVec3, prefer_normal: DVec3) -> Option<Geom> {
    let (center, radius, mut n) = circle_3p(a, b, c)?;
    let (mut s, mut e) = (a, c);
    if n.dot(prefer_normal) < 0.0 {
        n = -n;
        std::mem::swap(&mut s, &mut e);
    }
    Some(Geom::Arc { center, radius, start: angle_in_plane(center, n, s), end: angle_in_plane(center, n, e), normal: n })
}

// ---------------------------------------------------------------------------
// Transforms

/// Apply an affine transform. Circles and arcs stay exact under
/// similarity transforms (rotation, uniform scale, mirror); otherwise they
/// become polylines.
pub fn transform(g: &Geom, m: &DMat4) -> Geom {
    let tp = |p: DVec3| m.transform_point3(p);
    let lin = DMat3::from_mat4(*m);
    let sx = lin.x_axis.length();
    let uniform = (lin.y_axis.length() - sx).abs() < 1e-9 * sx.max(1.0)
        && (lin.z_axis.length() - sx).abs() < 1e-9 * sx.max(1.0);
    match g {
        Geom::Insert(ins) => Geom::Insert(Box::new(crate::block::transform(ins, m))),
        Geom::Point(p) => Geom::Point(tp(*p)),
        Geom::Image(img) => Geom::Image(Box::new(crate::doc::Image { pos: tp(img.pos), u: lin * img.u, v: lin * img.v, ..(**img).clone() })),
        Geom::Wipeout(pts) => Geom::Wipeout(pts.iter().map(|p| tp(*p)).collect()),
        // A window moves and sizes on the sheet; what it shows keeps its scale.
        Geom::Viewport(v) => {
            let k = lin.y_axis.length();
            let clip = v.clip.as_ref().map(|c| c.iter().map(|p| tp(p.extend(v.center.z)).truncate()).collect());
            Geom::Viewport(Box::new(crate::doc::Viewport { center: tp(v.center), width: v.width * sx, height: v.height * k, view_height: v.view_height * k, clip, ..(**v).clone() }))
        }
        Geom::Solid(s) => Geom::Solid(Box::new(crate::solid::transform(s, m))),
        Geom::Tolerance(t) => {
            // Mirrored frames stay readable, as AutoCAD keeps them.
            let n = t.normal.normalize_or(DVec3::Z);
            let xdir = t.dir.normalize_or(DVec3::X);
            let mut x = lin * xdir;
            let mut y = lin * n.cross(xdir);
            if lin.determinant() < 0.0 {
                // Undo whichever way the reflection turned it.
                if x.dot(xdir) >= 0.0 { y = -y } else { x = -x }
            }
            let nn = x.cross(y).normalize_or(n);
            Geom::Tolerance(Box::new(crate::doc::Tolerance { pos: tp(t.pos), dir: x.normalize_or(DVec3::X), normal: nn, height: t.height * y.length(), ..(**t).clone() }))
        }
        Geom::XLine { base, dir, ray } => Geom::XLine { base: tp(*base), dir: (lin * *dir).normalize_or(*dir), ray: *ray },
        Geom::Line(a, b) => Geom::Line(tp(*a), tp(*b)),
        Geom::Mesh(faces) => Geom::Mesh(faces.iter().map(|f| MeshFace { pts: f.pts.map(tp), hidden: f.hidden }).collect()),
        Geom::Circle { center, radius, normal } => {
            if !uniform {
                return as_polyline(circle_points(*center, *radius, *normal), true, m);
            }
            Geom::Circle { center: tp(*center), radius: radius * sx, normal: (lin * *normal).normalize_or(DVec3::Z) }
        }
        Geom::Arc { center, radius, start, end, normal } => {
            if !uniform {
                return as_polyline(arc_points(*center, *radius, *start, *end, *normal), false, m);
            }
            // A mirror turns counter-clockwise into clockwise about the
            // mapped normal; flipping the normal keeps start -> end CCW.
            let mut n = (lin * *normal).normalize_or(DVec3::Z);
            if lin.determinant() < 0.0 {
                n = -n;
            }
            let c = tp(*center);
            let s = tp(point_on_circle(*center, *radius, *normal, *start));
            let e = tp(point_on_circle(*center, *radius, *normal, *end));
            Geom::Arc { center: c, radius: radius * sx, start: angle_in_plane(c, n, s), end: angle_in_plane(c, n, e), normal: n }
        }
        Geom::Text(t) => Geom::Text(Box::new(transform_text(t, m))),
        Geom::AttDef(a) => Geom::AttDef(Box::new(crate::doc::AttDef { text: transform_text(&a.text, m), ..(**a).clone() })),
        Geom::Spline(sp) => {
            let mut sp = (**sp).clone();
            sp.ctrl.iter_mut().chain(sp.fit.iter_mut()).for_each(|p| *p = tp(*p));
            Geom::Spline(Box::new(sp))
        }
        Geom::Ellipse(e) => {
            if !uniform {
                return as_polyline(ellipse_points(e), e.is_closed(), m);
            }
            let major = lin * e.major;
            let minor = lin * e.minor();
            Geom::Ellipse(Box::new(Ellipse { center: tp(e.center), major, normal: major.cross(minor).normalize_or(DVec3::Z), ..(**e).clone() }))
        }
        Geom::Hatch(h) => {
            let mut h = (**h).clone();
            let (ax, _) = ocs_axes(h.normal);
            h.loops.iter_mut().flatten().for_each(|p| *p = tp(*p));
            h.normal = (lin * h.normal).normalize_or(DVec3::Z);
            h.origin = tp(h.origin);
            let x = lin * ax;
            let (nx, ny) = ocs_axes(h.normal);
            h.angle += x.dot(ny).atan2(x.dot(nx));
            h.scale *= if uniform { sx } else { lin.determinant().abs().cbrt() };
            Geom::Hatch(Box::new(h))
        }
        Geom::Dim(d) => {
            let mut d = (**d).clone();
            let (ax, ay) = ocs_axes(d.normal);
            let dir = lin * (ax * d.angle.cos() + ay * d.angle.sin());
            d.a = tp(d.a);
            d.b = tp(d.b);
            d.at = tp(d.at);
            d.c = tp(d.c);
            if lin.determinant() < 0.0 && d.kind == crate::doc::DimKind::Angular {
                // Mirroring turns the angle the other way round.
                std::mem::swap(&mut d.a, &mut d.b);
            }
            d.normal = (lin * d.normal).normalize_or(DVec3::Z);
            let (nx, ny) = ocs_axes(d.normal);
            d.angle = dir.dot(ny).atan2(dir.dot(nx));
            d.height *= if uniform { sx } else { lin.determinant().abs().cbrt() };
            Geom::Dim(Box::new(d))
        }
        Geom::Polyline { verts, normal, closed } => {
            let has_bulge = verts.iter().any(|v| v.bulge != 0.0);
            if has_bulge && !uniform {
                return as_polyline(polyline_points(verts, *normal, *closed), false, m);
            }
            // A mirror reverses turning direction relative to the mapped
            // normal, so bulges change sign.
            let sign = if lin.determinant() < 0.0 { -1.0 } else { 1.0 };
            Geom::Polyline {
                verts: verts.iter().map(|v| PolyVertex { pos: tp(v.pos), bulge: v.bulge * sign }).collect(),
                normal: (lin * *normal).normalize_or(DVec3::Z),
                closed: *closed,
            }
        }
    }
}

/// Text keeps reading forwards under a mirror (AutoCAD MIRRTEXT = 0):
/// the insertion point moves and the alignment flips instead.
fn transform_text(t: &crate::doc::Text, m: &DMat4) -> crate::doc::Text {
    let lin = DMat3::from_mat4(*m);
    let (ox, oy) = ocs_axes(t.normal);
    let xdir = ox * t.rotation.cos() + oy * t.rotation.sin();
    let ydir = t.normal.normalize_or(DVec3::Z).cross(xdir);
    let mut x = lin * xdir;
    let mut y = lin * ydir;
    let mut out = t.clone();
    if lin.determinant() < 0.0 {
        if x.dot(xdir) >= 0.0 && x.length() > 1e-12 {
            y = -y;
            out.valign = match t.valign {
                3 => if t.mtext { 1 } else { 0 },
                0 | 1 => 3,
                v => v,
            };
        } else {
            x = -x;
            out.halign = 2 - t.halign.min(2);
        }
    }
    let (sx, sy) = (x.length(), y.length());
    let n = x.cross(y).normalize_or(DVec3::Z);
    let (nx, ny) = ocs_axes(n);
    let xd = x / sx.max(1e-300);
    out.pos = m.transform_point3(t.pos);
    out.normal = n;
    out.rotation = xd.dot(ny).atan2(xd.dot(nx));
    out.height = t.height * sy;
    out.width = t.width * sx / sy.max(1e-300);
    out.wrap = t.wrap * sx;
    out
}

fn as_polyline(points: Vec<DVec3>, closed: bool, m: &DMat4) -> Geom {
    let mut pts: Vec<DVec3> = points.into_iter().map(|p| m.transform_point3(p)).collect();
    if closed && pts.len() > 1 && pts[0].distance(*pts.last().unwrap()) < 1e-12 {
        pts.pop();
    }
    let normal = if pts.len() >= 3 { (pts[1] - pts[0]).cross(pts[2] - pts[0]).normalize_or(DVec3::Z) } else { DVec3::Z };
    Geom::Polyline { verts: pts.into_iter().map(|p| PolyVertex { pos: p, bulge: 0.0 }).collect(), normal, closed }
}

pub fn rotation_about(base: DVec3, axis: DVec3, angle: f64) -> DMat4 {
    DMat4::from_translation(base) * DMat4::from_axis_angle(axis.normalize_or(DVec3::Z), angle) * DMat4::from_translation(-base)
}

pub fn scale_about(base: DVec3, f: f64) -> DMat4 {
    DMat4::from_translation(base) * DMat4::from_scale(DVec3::splat(f)) * DMat4::from_translation(-base)
}

/// Reflection across the plane through `p` with unit normal `m`.
pub fn mirror_across(p: DVec3, m: DVec3) -> DMat4 {
    let m = m.normalize();
    let r = DMat3::IDENTITY - DMat3::from_cols(m * m.x, m * m.y, m * m.z) * 2.0;
    DMat4::from_translation(p) * DMat4::from_mat3(r) * DMat4::from_translation(-p)
}

// ---------------------------------------------------------------------------
// Grips

/// Grip points shown on a selected entity.
pub fn grips(g: &Geom) -> Vec<DVec3> {
    match g {
        Geom::Point(p) => vec![*p],
        Geom::Line(a, b) => vec![*a, (*a + *b) * 0.5, *b],
        // The base point; turning it is the rotate command's job.
        Geom::XLine { base, .. } => vec![*base],
        // The corner the picture hangs from, and the far corner that sizes it.
        Geom::Image(img) => vec![img.pos, img.pos + img.u * img.size[0] + img.v * img.size[1]],
        Geom::Wipeout(pts) => pts.clone(),
        Geom::Viewport(v) => vec![v.center, v.corners()[2]],
        Geom::Circle { center, radius, normal } => {
            let mut v = vec![*center];
            v.extend((0..4).map(|i| point_on_circle(*center, *radius, *normal, i as f64 * TAU / 4.0)));
            v
        }
        Geom::Arc { center, radius, start, end, normal } => {
            let sweep = ccw_sweep(*start, *end);
            vec![
                *center,
                point_on_circle(*center, *radius, *normal, *start),
                point_on_circle(*center, *radius, *normal, start + sweep * 0.5),
                point_on_circle(*center, *radius, *normal, *end),
            ]
        }
        Geom::Polyline { verts, .. } => verts.iter().map(|v| v.pos).collect(),
        Geom::Mesh(faces) if faces.len() == 1 => {
            let f = &faces[0];
            if f.is_triangle() { f.pts[..3].to_vec() } else { f.pts.to_vec() }
        }
        Geom::Mesh(_) => Vec::new(),
        Geom::Text(t) => vec![t.pos],
        Geom::Tolerance(t) => vec![t.pos],
        Geom::Solid(_) => Vec::new(),
        Geom::AttDef(a) => vec![a.text.pos],
        Geom::Ellipse(e) => vec![e.center, e.center + e.major, e.center + e.minor()],
        Geom::Spline(sp) => if sp.ctrl.is_empty() { sp.fit.clone() } else { sp.ctrl.clone() },
        Geom::Hatch(_) => Vec::new(),
        Geom::Dim(d) if d.kind == crate::doc::DimKind::Angular => vec![d.a, d.b, d.at, d.c],
        Geom::Dim(d) => vec![d.a, d.b, d.at],
        Geom::Insert(ins) => vec![ins.pos],
    }
}

/// `g` with grip `i` moved to `p`.
pub fn apply_grip(g: &Geom, i: usize, p: DVec3) -> Geom {
    let mut out = g.clone();
    match &mut out {
        Geom::Point(q) => *q = p,
        Geom::XLine { base, .. } => *base = p,
        Geom::Image(img) => match i {
            0 => img.pos = p,
            _ => {
                // Resize, keeping the proportions and the lower-left corner.
                let diag = img.u * img.size[0] + img.v * img.size[1];
                let k = (p - img.pos).dot(diag) / diag.length_squared();
                if k > 1e-9 {
                    img.u *= k;
                    img.v *= k;
                }
            }
        },
        Geom::Wipeout(pts) => {
            if let Some(q) = pts.get_mut(i) {
                *q = p;
            }
        }
        // Centre moves it; the corner sizes the window, the scale stays.
        Geom::Viewport(v) => match i {
            0 => v.center = p,
            _ => {
                let (w, h) = ((p.x - v.center.x).abs() * 2.0, (p.y - v.center.y).abs() * 2.0);
                if w > 1e-9 && h > 1e-9 {
                    // A clip outline stretches with the window.
                    let (kx, ky) = (w / v.width.max(1e-12), h / v.height.max(1e-12));
                    let c = v.center.truncate();
                    if let Some(clip) = &mut v.clip {
                        for q in clip.iter_mut() {
                            *q = c + (*q - c) * glam::DVec2::new(kx, ky);
                        }
                    }
                    v.view_height *= h / v.height.max(1e-12);
                    v.width = w;
                    v.height = h;
                }
            }
        },
        Geom::Line(a, b) => match i {
            0 => *a = p,
            2 => *b = p,
            _ => {
                let d = p - (*a + *b) * 0.5;
                *a += d;
                *b += d;
            }
        },
        Geom::Circle { center, radius, normal } => {
            if i == 0 {
                *center = p;
            } else {
                let q = plane_coords(p, *center, *normal);
                *radius = q.length().max(1e-9);
            }
        }
        Geom::Arc { center, radius, start, end, normal } => {
            let sweep = ccw_sweep(*start, *end);
            let s = point_on_circle(*center, *radius, *normal, *start);
            let m = point_on_circle(*center, *radius, *normal, *start + sweep * 0.5);
            let e = point_on_circle(*center, *radius, *normal, *end);
            let n = *normal;
            match i {
                0 => *center = p,
                1..=3 => {
                    let (a, b, c) = match i {
                        1 => (p, m, e),
                        2 => (s, p, e),
                        _ => (s, m, p),
                    };
                    if let Some(arc) = arc_3p(a, b, c, n) {
                        out = arc;
                    }
                }
                _ => {}
            }
        }
        Geom::Polyline { verts, .. } => {
            if let Some(v) = verts.get_mut(i) {
                v.pos = p;
            }
        }
        Geom::Text(t) => t.pos = p,
        Geom::Tolerance(t) => t.pos = p,
        Geom::Solid(_) => {}
        Geom::AttDef(a) => a.text.pos = p,
        Geom::Ellipse(e) => match i {
            0 => e.center = p,
            1 => {
                let major = p - e.center;
                if major.length() > 1e-12 {
                    let r_minor = e.minor().length();
                    e.major = major;
                    e.ratio = (r_minor / major.length()).max(1e-6);
                }
            }
            _ => e.ratio = ((p - e.center).length() / e.major.length().max(1e-300)).max(1e-6),
        },
        Geom::Spline(sp) => {
            let pts = if sp.ctrl.is_empty() { &mut sp.fit } else { &mut sp.ctrl };
            if let Some(q) = pts.get_mut(i) {
                *q = p;
            }
        }
        Geom::Hatch(_) => {}
        Geom::Insert(ins) => {
            // The only grip moves the whole insert, attributes too.
            let moved = crate::block::transform(ins, &glam::DMat4::from_translation(p - ins.pos));
            **ins = moved;
        }
        Geom::Dim(d) => match i {
            0 => d.a = p,
            1 => d.b = p,
            3 => d.c = p,
            _ => d.at = p,
        },
        Geom::Mesh(faces) => {
            if let Some(f) = faces.get_mut(0) {
                let tri = f.is_triangle();
                f.pts[i.min(3)] = p;
                if tri && i == 2 {
                    f.pts[3] = p;
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Offset

/// Offset `g` by `dist` towards the side of `side`. `normal` is the
/// working plane normal, used for lines.
pub fn offset(g: &Geom, dist: f64, side: DVec3, normal: DVec3) -> Option<Geom> {
    match g {
        Geom::Line(a, b) => {
            let dir = (*b - *a).normalize_or_zero();
            let perp = normal.cross(dir).normalize_or_zero();
            if perp == DVec3::ZERO {
                return None;
            }
            let s = if (side - *a).dot(perp) >= 0.0 { 1.0 } else { -1.0 };
            let d = perp * dist * s;
            Some(Geom::Line(*a + d, *b + d))
        }
        Geom::XLine { base, dir, ray } => {
            let perp = normal.cross(*dir).normalize_or_zero();
            if perp == DVec3::ZERO {
                return None;
            }
            let s = if (side - *base).dot(perp) >= 0.0 { 1.0 } else { -1.0 };
            Some(Geom::XLine { base: *base + perp * dist * s, dir: *dir, ray: *ray })
        }
        Geom::Circle { center, radius, normal } => {
            let outside = plane_coords(side, *center, *normal).length() > *radius;
            let r = if outside { radius + dist } else { radius - dist };
            (r > 1e-9).then_some(Geom::Circle { center: *center, radius: r, normal: *normal })
        }
        Geom::Arc { center, radius, start, end, normal } => {
            let outside = plane_coords(side, *center, *normal).length() > *radius;
            let r = if outside { radius + dist } else { radius - dist };
            (r > 1e-9).then_some(Geom::Arc { center: *center, radius: r, start: *start, end: *end, normal: *normal })
        }
        Geom::Polyline { verts, normal, closed } => offset_polyline(verts, *normal, *closed, dist, side),
        _ => None,
    }
}

fn offset_polyline(verts: &[PolyVertex], normal: DVec3, closed: bool, dist: f64, side: DVec3) -> Option<Geom> {
    if verts.iter().any(|v| v.bulge != 0.0) || verts.len() < 2 {
        return None;
    }
    let n = normal.normalize_or(DVec3::Z);
    let (ax, ay) = ocs_axes(n);
    let to2 = |p: DVec3| DVec2::new(p.dot(ax), p.dot(ay));
    let elev = verts[0].pos.dot(n);
    let pts: Vec<DVec2> = verts.iter().map(|v| to2(v.pos)).collect();
    let count = pts.len();
    let segs = if closed { count } else { count - 1 };
    // Which side: the nearest segment decides.
    let sp = to2(side);
    let (mut best, mut best_d) = (0, f64::INFINITY);
    for i in 0..segs {
        let (a, b) = (pts[i], pts[(i + 1) % count]);
        let t = ((sp - a).dot(b - a) / (b - a).length_squared().max(1e-30)).clamp(0.0, 1.0);
        let d = sp.distance(a + (b - a) * t);
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    let left = |i: usize| {
        let d = (pts[(i + 1) % count] - pts[i]).normalize_or_zero();
        DVec2::new(-d.y, d.x)
    };
    let s = if (sp - pts[best]).dot(left(best)) >= 0.0 { dist } else { -dist };
    // Offset each segment, then join neighbours at their intersection.
    let lines: Vec<(DVec2, DVec2)> = (0..segs).map(|i| (pts[i] + left(i) * s, pts[(i + 1) % count] + left(i) * s)).collect();
    let meet = |l1: (DVec2, DVec2), l2: (DVec2, DVec2)| {
        let (d1, d2) = (l1.1 - l1.0, l2.1 - l2.0);
        let den = d1.perp_dot(d2);
        if den.abs() < 1e-12 { l1.1 } else { l1.0 + d1 * ((l2.0 - l1.0).perp_dot(d2) / den) }
    };
    let mut out = Vec::new();
    for i in 0..count {
        let p = if closed {
            meet(lines[(i + segs - 1) % segs], lines[i % segs])
        } else if i == 0 {
            lines[0].0
        } else if i == count - 1 {
            lines[segs - 1].1
        } else {
            meet(lines[i - 1], lines[i])
        };
        out.push(PolyVertex { pos: ax * p.x + ay * p.y + n * elev, bulge: 0.0 });
    }
    Some(Geom::Polyline { verts: out, normal: n, closed })
}

// ---------------------------------------------------------------------------
// 3D: boxes and extrusion

/// Ear-clipping triangulation of a simple polygon (either winding).
pub fn triangulate(poly: &[DVec2]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return Vec::new();
    }
    let area: f64 = (0..n).map(|i| poly[i].perp_dot(poly[(i + 1) % n])).sum();
    let mut idx: Vec<usize> = if area >= 0.0 { (0..n).collect() } else { (0..n).rev().collect() };
    let mut out = Vec::new();
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let (i0, i1, i2) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (poly[i0], poly[i1], poly[i2]);
            if (b - a).perp_dot(c - b) <= 1e-12 {
                continue; // reflex or degenerate
            }
            let inside = idx.iter().any(|&j| {
                if j == i0 || j == i1 || j == i2 {
                    return false;
                }
                let p = poly[j];
                (b - a).perp_dot(p - a) >= 0.0 && (c - b).perp_dot(p - b) >= 0.0 && (a - c).perp_dot(p - c) >= 0.0
            });
            if !inside {
                out.push([i0, i1, i2]);
                idx.remove(k);
                clipped = true;
                break;
            }
        }
        if !clipped {
            break;
        }
    }
    if idx.len() == 3 {
        out.push([idx[0], idx[1], idx[2]]);
    }
    out
}

/// Closed profile of a curve as (points, is_corner, plane normal).
pub fn closed_profile(g: &Geom) -> Option<(Vec<DVec3>, Vec<bool>, DVec3)> {
    match g {
        Geom::Circle { center, radius, normal } => {
            let mut p = circle_points(*center, *radius, *normal);
            p.pop();
            let k = p.len();
            Some((p, vec![false; k], normal.normalize_or(DVec3::Z)))
        }
        Geom::Polyline { verts, normal, closed: true } if verts.len() >= 3 => {
            let mut m = polyline_points_marked(verts, *normal, true);
            m.pop(); // closing duplicate of the first point
            Some((m.iter().map(|x| x.0).collect(), m.iter().map(|x| x.1).collect(), normal.normalize_or(DVec3::Z)))
        }
        _ => None,
    }
}

/// Prism from a closed profile, `height` along `dir`.
pub fn extrude(g: &Geom, height: f64) -> Option<Geom> {
    let (pts, corner, n) = closed_profile(g)?;
    let up = n * height;
    let k = pts.len();
    let mut faces = Vec::new();
    for i in 0..k {
        let j = (i + 1) % k;
        let mut hidden = 0u8;
        // Edges: 0 bottom, 1 vertical at j, 2 top, 3 vertical at i.
        if !corner[j] {
            hidden |= 1 << 1;
        }
        if !corner[i] {
            hidden |= 1 << 3;
        }
        faces.push(MeshFace { pts: [pts[i], pts[j], pts[j] + up, pts[i] + up], hidden });
    }
    let (ax, ay) = ocs_axes(n);
    let flat: Vec<DVec2> = pts.iter().map(|p| DVec2::new(p.dot(ax), p.dot(ay))).collect();
    for [a, b, c] in triangulate(&flat) {
        for off in [DVec3::ZERO, up] {
            // Only polygon boundary edges stay visible.
            let boundary = |x: usize, y: usize| (x + 1) % k == y || (y + 1) % k == x;
            let mut hidden = 1 << 2; // degenerate c -> c
            if !boundary(a, b) {
                hidden |= 1 << 0;
            }
            if !boundary(b, c) {
                hidden |= 1 << 1;
            }
            if !boundary(c, a) {
                hidden |= 1 << 3;
            }
            faces.push(MeshFace { pts: [pts[a] + off, pts[b] + off, pts[c] + off, pts[c] + off], hidden });
        }
    }
    Some(Geom::Mesh(faces))
}

/// Box on the rectangle `p1`/`p2` in the plane of `n`, `height` along `n`.
pub fn make_box(p1: DVec3, p2: DVec3, n: DVec3, height: f64) -> Geom {
    let rect = rect_corners(p1, p2, n);
    let poly = Geom::Polyline { verts: rect.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal: n, closed: true };
    extrude(&poly, height).unwrap_or(Geom::Mesh(Vec::new()))
}

/// Corners of the axis-aligned rectangle (in the plane of `n`) spanned by two points.
pub fn rect_corners(p1: DVec3, p2: DVec3, n: DVec3) -> [DVec3; 4] {
    let (ax, ay) = plane_axes(n);
    let d = p2 - p1;
    let (u, v) = (ax * d.dot(ax), ay * d.dot(ay));
    [p1, p1 + u, p1 + u + v, p1 + v]
}

/// In-plane X/Y axes for a working plane: world-aligned where possible.
/// Normal of a polygon's plane (Newell's method); Z for a degenerate one.
pub fn polygon_normal(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for (i, a) in pts.iter().enumerate() {
        let b = pts[(i + 1) % pts.len()];
        n += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    // Flat drawings stay in the XY plane whichever way round they go.
    if n.length() < 1e-12 || (n.z < 0.0 && n.x.abs() < 1e-9 && n.y.abs() < 1e-9) { DVec3::Z } else { n.normalize() }
}

pub fn plane_axes(n: DVec3) -> (DVec3, DVec3) {
    let n = n.normalize_or(DVec3::Z);
    if n.z.abs() > 0.999 {
        (DVec3::X, n.cross(DVec3::X).normalize())
    } else {
        ocs_axes(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        a.distance(b) < 1e-6
    }

    #[test]
    fn line_line_and_line_circle_intersections() {
        let s1 = Prim::Seg(DVec3::new(0.0, 0.0, 0.0), DVec3::new(10.0, 10.0, 0.0));
        let s2 = Prim::Seg(DVec3::new(0.0, 10.0, 0.0), DVec3::new(10.0, 0.0, 0.0));
        let x = intersect(&s1, &s2, 1e-6);
        assert_eq!(x.len(), 1);
        assert!(close(x[0], DVec3::new(5.0, 5.0, 0.0)));

        let circle = prims(&Geom::Circle { center: DVec3::ZERO, radius: 5.0, normal: DVec3::Z })[0];
        let h = Prim::Seg(DVec3::new(-10.0, 3.0, 0.0), DVec3::new(10.0, 3.0, 0.0));
        let mut x = intersect(&h, &circle, 1e-6);
        x.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap());
        assert_eq!(x.len(), 2);
        assert!(close(x[0], DVec3::new(-4.0, 3.0, 0.0)) && close(x[1], DVec3::new(4.0, 3.0, 0.0)));
    }

    #[test]
    fn arc_intersection_respects_sweep() {
        // Upper half circle only.
        let arc = prims(&Geom::Arc { center: DVec3::ZERO, radius: 5.0, start: 0.0, end: std::f64::consts::PI, normal: DVec3::Z })[0];
        let v = Prim::Seg(DVec3::new(3.0, -10.0, 0.0), DVec3::new(3.0, 10.0, 0.0));
        let x = intersect(&v, &arc, 1e-6);
        assert_eq!(x.len(), 1);
        assert!(close(x[0], DVec3::new(3.0, 4.0, 0.0)));
    }

    #[test]
    fn offset_closed_square_outwards() {
        let sq = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]
            .map(|(x, y)| PolyVertex { pos: DVec3::new(x, y, 0.0), bulge: 0.0 })
            .to_vec();
        let g = Geom::Polyline { verts: sq, normal: DVec3::Z, closed: true };
        let Some(Geom::Polyline { verts, .. }) = offset(&g, 1.0, DVec3::new(-5.0, 5.0, 0.0), DVec3::Z) else { panic!() };
        assert!(close(verts[0].pos, DVec3::new(-1.0, -1.0, 0.0)), "{:?}", verts[0].pos);
        assert!(close(verts[2].pos, DVec3::new(11.0, 11.0, 0.0)));
    }

    #[test]
    fn triangulates_l_shape() {
        let l = [(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (1.0, 1.0), (1.0, 2.0), (0.0, 2.0)].map(|(x, y)| DVec2::new(x, y));
        let t = triangulate(&l);
        assert_eq!(t.len(), 4);
        let area: f64 = t.iter().map(|[a, b, c]| (l[*b] - l[*a]).perp_dot(l[*c] - l[*a]).abs() / 2.0).sum();
        assert!((area - 3.0).abs() < 1e-9);
    }

    #[test]
    fn mirror_keeps_arc_on_same_circle() {
        let arc = Geom::Arc { center: DVec3::new(5.0, 0.0, 0.0), radius: 2.0, start: 0.0, end: 1.0, normal: DVec3::Z };
        let m = mirror_across(DVec3::ZERO, DVec3::X);
        let Geom::Arc { center, radius, .. } = transform(&arc, &m) else { panic!() };
        assert!(close(center, DVec3::new(-5.0, 0.0, 0.0)) && (radius - 2.0).abs() < 1e-9);
    }
}
