//! Hatches: built-in patterns, pattern lines and fills, and finding the
//! boundary around a clicked point.

use crate::doc::{Document, Geom, Hatch, PatLine, ocs_axes};
use crate::text::Layout;
use glam::{DVec2, DVec3};

/// (name, Korean description, lines as in a .pat file:
/// angle°, x, y, dx along the line, dy across it, dashes…)
const PATTERNS: &[(&str, &str, &[&[f64]])] = &[
    ("SOLID", "채우기", &[]),
    ("ANSI31", "사선 (철, 일반 단면)", &[&[45.0, 0.0, 0.0, 0.0, 3.175]]),
    ("ANSI32", "사선 이중 (강철)", &[&[45.0, 0.0, 0.0, 0.0, 9.525], &[45.0, 4.490128, 0.0, 0.0, 9.525]]),
    ("ANSI37", "격자 사선 (납, 아연)", &[&[45.0, 0.0, 0.0, 0.0, 3.175], &[135.0, 0.0, 0.0, 0.0, 3.175]]),
    ("ANSI38", "사선 + 점선", &[&[45.0, 0.0, 0.0, 0.0, 3.175], &[135.0, 0.0, 0.0, 6.35, 3.175, 7.9375, -4.7625]]),
    ("NET", "격자", &[&[0.0, 0.0, 0.0, 0.0, 3.175], &[90.0, 0.0, 0.0, 0.0, 3.175]]),
    ("LINE", "가로선", &[&[0.0, 0.0, 0.0, 0.0, 3.175]]),
    ("DOTS", "점", &[&[0.0, 0.0, 0.0, 0.79375, 1.5875, 0.0, -1.5875]]),
    ("BRICK", "벽돌", &[&[0.0, 0.0, 0.0, 0.0, 6.35], &[90.0, 0.0, 0.0, 6.35, 6.35, 6.35, -6.35], &[90.0, 6.35, 0.0, 6.35, 6.35, -6.35, 6.35]]),
    ("AR-CONC", "콘크리트 (간략)", &[&[50.0, 0.0, 0.0, 4.12, -5.89, 0.8, -8.02], &[355.0, 0.0, 0.0, -2.55, 6.03, 0.6, -6.6], &[100.45, 0.6, 0.0, 6.9, -0.5, 0.65, -7.5]]),
    ("EARTH", "흙", &[&[0.0, 0.0, 0.0, 6.35, 6.35, 6.35, -6.35], &[0.0, 0.0, 2.38125, 6.35, 6.35, 6.35, -6.35], &[0.0, 0.0, 4.7625, 6.35, 6.35, 6.35, -6.35], &[90.0, 0.79375, 5.55625, 6.35, 6.35, 6.35, -6.35], &[90.0, 3.175, 5.55625, 6.35, 6.35, 6.35, -6.35], &[90.0, 5.55625, 5.55625, 6.35, 6.35, 6.35, -6.35]]),
];

pub fn pattern_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    PATTERNS.iter().map(|(n, d, _)| (*n, *d))
}

/// Pattern lines of a built-in pattern, None if unknown.
pub fn pattern(name: &str) -> Option<Vec<PatLine>> {
    let (_, _, rows) = PATTERNS.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name))?;
    Some(
        rows.iter()
            .map(|r| {
                let a = r[0].to_radians();
                let (dx, dy) = (r[3], r[4]);
                // .pat offsets are along / across the line; store them absolute.
                let off = DVec2::new(dx * a.cos() - dy * a.sin(), dx * a.sin() + dy * a.cos());
                PatLine { angle: a, base: DVec2::new(r[1], r[2]), offset: off, dashes: r[5..].to_vec() }
            })
            .collect(),
    )
}

pub fn new_hatch(loops: Vec<Vec<DVec3>>, normal: DVec3, name: &str, scale: f64, angle: f64) -> Hatch {
    let solid = name.eq_ignore_ascii_case("SOLID");
    let origin = {
        // Pattern anchored at the OCS origin, at the boundary's elevation.
        let z = loops.first().and_then(|l| l.first()).map(|p| p.dot(normal)).unwrap_or(0.0);
        normal * z
    };
    Hatch { loops, normal, pattern: name.to_ascii_uppercase(), solid, lines: pattern(name).unwrap_or_default(), scale, angle, origin }
}

fn to2(p: DVec3, ax: DVec3, ay: DVec3) -> DVec2 {
    DVec2::new(p.dot(ax), p.dot(ay))
}

/// Most pattern segments drawn for one hatch, so a tiny scale on a big
/// area cannot freeze the program.
const MAX_SEGMENTS: usize = 150_000;

pub fn layout(h: &Hatch) -> Layout {
    let (ax, ay) = ocs_axes(h.normal);
    let elev = h.normal * h.loops.first().and_then(|l| l.first()).map(|p| p.dot(h.normal)).unwrap_or(0.0);
    let to3 = |q: DVec2| ax * q.x + ay * q.y + elev;
    let loops: Vec<Vec<DVec2>> = h.loops.iter().map(|l| l.iter().map(|p| to2(*p, ax, ay)).collect()).collect();
    let mut out = Layout::default();
    if loops.iter().all(|l| l.len() < 3) {
        return out;
    }
    if h.solid {
        for t in fill(&loops) {
            out.tris.push(t.map(to3));
        }
        return out;
    }
    let org = to2(h.origin, ax, ay);
    let (lo, hi) = loops.iter().flatten().fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    let rot = |v: DVec2| DVec2::from_angle(h.angle).rotate(v);
    let s = h.scale.max(1e-12);
    let edges: Vec<(DVec2, DVec2)> = loops.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()]))).collect();
    let mut budget = MAX_SEGMENTS;
    for pl in &h.lines {
        let a = pl.angle + h.angle;
        let d = DVec2::from_angle(a);
        let nrm = d.perp();
        let base = org + rot(pl.base * s);
        let off = rot(pl.offset * s);
        let spacing = off.dot(nrm);
        if spacing.abs() < 1e-12 {
            continue;
        }
        let corners = [lo, DVec2::new(hi.x, lo.y), hi, DVec2::new(lo.x, hi.y)];
        let (pmin, pmax) = corners.iter().map(|c| (c - base).dot(nrm)).fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| (a.min(v), b.max(v)));
        let (k0, k1) = {
            let (x, y) = ((pmin / spacing).floor(), (pmax / spacing).ceil());
            (x.min(y) as i64, x.max(y) as i64)
        };
        if (k1 - k0) as usize > budget {
            continue;
        }
        let dashes: Vec<f64> = pl.dashes.iter().map(|v| v * s).collect();
        let period: f64 = dashes.iter().map(|v| v.abs()).sum();
        for k in k0..=k1 {
            let p0 = base + off * k as f64;
            // Crossings of this line with the boundary, as positions along d.
            let mut ts: Vec<f64> = Vec::new();
            for (e0, e1) in &edges {
                let (s0, s1) = ((e0 - p0).dot(nrm), (e1 - p0).dot(nrm));
                if (s0 > 0.0) != (s1 > 0.0) {
                    let f = s0 / (s0 - s1);
                    ts.push((e0.lerp(*e1, f) - p0).dot(d));
                }
            }
            ts.sort_by(f64::total_cmp);
            for pair in ts.as_chunks::<2>().0 {
                let (t0, t1) = (pair[0], pair[1]);
                if dashes.is_empty() || period < 1e-12 {
                    out.strokes.push(vec![to3(p0 + d * t0), to3(p0 + d * t1)]);
                    budget = budget.saturating_sub(1);
                    continue;
                }
                // Walk the dash sequence from the period before t0.
                let mut t = (t0 / period).floor() * period;
                'walk: loop {
                    for &len in &dashes {
                        let next = t + len.abs();
                        if t >= t1 {
                            break 'walk;
                        }
                        if len >= 0.0 {
                            let (a, b) = (t.max(t0), next.max(t + period * 1e-3).min(t1));
                            if b > a && a < t1 {
                                out.strokes.push(vec![to3(p0 + d * a), to3(p0 + d * b)]);
                                budget = budget.saturating_sub(1);
                                if budget == 0 {
                                    return out;
                                }
                            }
                        }
                        t = next;
                    }
                }
            }
            if budget == 0 {
                return out;
            }
        }
    }
    out
}

/// Even-odd fill of 2D loops.
fn fill(loops: &[Vec<DVec2>]) -> Vec<[DVec2; 3]> {
    use lyon_tessellation::math::point;
    use lyon_tessellation::{BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, VertexBuffers};
    // Tessellate near the origin for f32 precision.
    let c = loops.iter().flatten().fold(DVec2::ZERO, |a, p| a + *p) / loops.iter().map(|l| l.len()).sum::<usize>().max(1) as f64;
    let mut b = lyon_tessellation::path::Path::builder();
    for l in loops.iter().filter(|l| l.len() >= 3) {
        b.begin(point((l[0].x - c.x) as f32, (l[0].y - c.y) as f32));
        for p in &l[1..] {
            b.line_to(point((p.x - c.x) as f32, (p.y - c.y) as f32));
        }
        b.end(true);
    }
    let path = b.build();
    let mut buf: VertexBuffers<DVec2, u32> = VertexBuffers::new();
    let size = loops.iter().flatten().map(|p| (*p - c).length()).fold(0.0, f64::max);
    let ok = FillTessellator::new().tessellate_path(
        &path,
        &FillOptions::tolerance((size * 1e-4).max(1e-6) as f32).with_fill_rule(FillRule::EvenOdd),
        &mut BuffersBuilder::new(&mut buf, |v: FillVertex| DVec2::new(v.position().x as f64 + c.x, v.position().y as f64 + c.y)),
    );
    if ok.is_err() {
        return Vec::new();
    }
    buf.indices.as_chunks::<3>().0.iter().map(|t| [buf.vertices[t[0] as usize], buf.vertices[t[1] as usize], buf.vertices[t[2] as usize]]).collect()
}

/// Signed area of a 2D loop.
fn area(l: &[DVec2]) -> f64 {
    (0..l.len()).map(|i| l[i].perp_dot(l[(i + 1) % l.len()])).sum::<f64>() * 0.5
}

pub fn hatch_area(h: &Hatch) -> f64 {
    let (ax, ay) = ocs_axes(h.normal);
    let loops: Vec<Vec<DVec2>> = h.loops.iter().map(|l| l.iter().map(|p| to2(*p, ax, ay)).collect()).collect();
    // Outer minus holes (even-odd, loops assumed nested at most one deep).
    let mut areas: Vec<f64> = loops.iter().map(|l| area(l).abs()).collect();
    areas.sort_by(|a, b| b.total_cmp(a));
    areas.first().copied().unwrap_or(0.0) - areas.iter().skip(1).sum::<f64>()
}

fn inside(p: DVec2, l: &[DVec2]) -> bool {
    let mut c = false;
    let n = l.len();
    for i in 0..n {
        let (a, b) = (l[i], l[(i + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            c = !c;
        }
    }
    c
}

/// The boundary around `p` in the plane of `normal`: the smallest area
/// enclosed by the drawing's lines, arcs and curves (they may cross or
/// meet end to end), plus the outlines directly inside it (islands).
#[cfg(test)]
pub fn find_boundary(doc: &Document, p: DVec3, normal: DVec3) -> Option<Vec<Vec<DVec3>>> {
    Regions::new(doc, normal, p.dot(normal)).boundary(p)
}

/// One closed face of the drawing's line graph, in plane coordinates.
struct Face {
    pts: Vec<DVec2>,
    /// Signed: positive for bounded faces (counter-clockwise), negative
    /// for the outline around a connected group of lines.
    area: f64,
    lo: DVec2,
    hi: DVec2,
}

impl Face {
    fn contains(&self, q: DVec2) -> bool {
        q.x >= self.lo.x && q.y >= self.lo.y && q.x <= self.hi.x && q.y <= self.hi.y && inside(q, &self.pts)
    }
}

/// All areas the curves in one plane divide it into. Built once per hatch
/// command, then asked for the area around each point.
pub struct Regions {
    faces: Vec<Face>,
    ax: DVec3,
    ay: DVec3,
    n: DVec3,
    z: f64,
}

/// Curves taking part in boundaries, flattened into the plane.
fn plane_segments(doc: &Document, n: DVec3, z: f64, ax: DVec3, ay: DVec3) -> Vec<(DVec2, DVec2)> {
    let mut segs = Vec::new();
    for (i, e) in doc.entities.iter().enumerate() {
        if !doc.is_visible(i) {
            continue;
        }
        if !matches!(e.geom, Geom::Line(..) | Geom::Arc { .. } | Geom::Circle { .. } | Geom::Polyline { .. } | Geom::Ellipse(_) | Geom::Spline(_)) {
            continue;
        }
        for strip in crate::geom::strips(&e.geom) {
            let size = strip.iter().map(|x| x.distance(strip[0])).fold(0.0, f64::max).max(1e-9);
            // Only curves lying in the working plane.
            if strip.iter().any(|x| (x.dot(n) - z).abs() > size * 1e-6 + 1e-9) {
                continue;
            }
            for w in strip.windows(2) {
                let (a, b) = (to2(w[0], ax, ay), to2(w[1], ax, ay));
                if a.distance(b) > 0.0 {
                    segs.push((a, b));
                }
            }
        }
    }
    segs
}

/// Splits segments wherever they cross or touch, so every crossing is a
/// shared vertex. Returns the pieces.
fn split_segments(segs: &[(DVec2, DVec2)], tol: f64) -> Vec<(DVec2, DVec2)> {
    let mut cuts: Vec<Vec<f64>> = vec![Vec::new(); segs.len()];
    // Sweep along x: only segments whose x ranges overlap are compared.
    let mut order: Vec<usize> = (0..segs.len()).collect();
    let minx = |i: usize| segs[i].0.x.min(segs[i].1.x);
    let maxx = |i: usize| segs[i].0.x.max(segs[i].1.x);
    order.sort_by(|a, b| minx(*a).total_cmp(&minx(*b)));
    let mut active: Vec<usize> = Vec::new();
    for &i in &order {
        let x0 = minx(i) - tol;
        active.retain(|&j| maxx(j) >= x0);
        let (a, b) = segs[i];
        let (ylo, yhi) = (a.y.min(b.y) - tol, a.y.max(b.y) + tol);
        for &j in &active {
            let (c, d) = segs[j];
            if c.y.max(d.y) < ylo || c.y.min(d.y) > yhi {
                continue;
            }
            let (r, s) = (b - a, d - c);
            let den = r.perp_dot(s);
            let (lr, ls) = (r.length(), s.length());
            if den.abs() > 1e-12 * lr * ls {
                let t = (c - a).perp_dot(s) / den;
                let u = (c - a).perp_dot(r) / den;
                let (et, eu) = (tol / lr, tol / ls);
                if t >= -et && t <= 1.0 + et && u >= -eu && u <= 1.0 + eu {
                    cuts[i].push(t.clamp(0.0, 1.0));
                    cuts[j].push(u.clamp(0.0, 1.0));
                }
            } else {
                // Parallel: where they overlap, each ends on the other.
                let on = |p: DVec2, a: DVec2, r: DVec2, l: f64| -> Option<f64> {
                    let t = (p - a).dot(r) / (l * l);
                    ((-1e-12..=1.0 + 1e-12).contains(&t) && (a + r * t).distance(p) <= tol).then_some(t.clamp(0.0, 1.0))
                };
                for p in [c, d] {
                    if let Some(t) = on(p, a, r, lr) {
                        cuts[i].push(t);
                    }
                }
                for p in [a, b] {
                    if let Some(u) = on(p, c, s, ls) {
                        cuts[j].push(u);
                    }
                }
            }
        }
        active.push(i);
    }
    let mut out = Vec::new();
    for (k, (a, b)) in segs.iter().enumerate() {
        let c = &mut cuts[k];
        c.push(0.0);
        c.push(1.0);
        c.sort_by(f64::total_cmp);
        for w in c.windows(2) {
            if w[1] > w[0] {
                out.push((a.lerp(*b, w[0]), a.lerp(*b, w[1])));
            }
        }
    }
    out
}

impl Regions {
    pub fn new(doc: &Document, normal: DVec3, z: f64) -> Regions {
        let n = normal.normalize_or(DVec3::Z);
        let (ax, ay) = ocs_axes(n);
        let segs = plane_segments(doc, n, z, ax, ay);
        let (lo, hi) = segs.iter().flat_map(|s| [s.0, s.1]).fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(p), hi.max(p)));
        let extent = if segs.is_empty() { 1.0 } else { (hi - lo).max_element().max(1e-9) };
        // Ends this close count as touching.
        let tol = extent * 1e-7;
        let pieces = split_segments(&segs, tol);

        // Merge nearby points into vertices.
        let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
        let mut verts: Vec<DVec2> = Vec::new();
        let mut vertex = |p: DVec2| -> usize {
            let key = ((p.x / tol).floor() as i64, (p.y / tol).floor() as i64);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    if let Some(list) = grid.get(&(key.0 + dx, key.1 + dy)) {
                        for &v in list {
                            if verts[v].distance(p) <= tol {
                                return v;
                            }
                        }
                    }
                }
            }
            verts.push(p);
            grid.entry(key).or_default().push(verts.len() - 1);
            verts.len() - 1
        };
        let mut edges: Vec<(usize, usize)> = pieces
            .iter()
            .map(|(a, b)| {
                let (u, v) = (vertex(*a), vertex(*b));
                (u.min(v), u.max(v))
            })
            .filter(|(u, v)| u != v)
            .collect();
        edges.sort_unstable();
        edges.dedup();

        // Drop loose ends: lines sticking out bound nothing.
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); verts.len()];
        for &(u, v) in &edges {
            adj[u].push(v);
            adj[v].push(u);
        }
        let mut stack: Vec<usize> = (0..verts.len()).filter(|&v| adj[v].len() == 1).collect();
        while let Some(v) = stack.pop() {
            if adj[v].len() != 1 {
                continue;
            }
            let u = adj[v][0];
            adj[v].clear();
            adj[u].retain(|&x| x != v);
            if adj[u].len() == 1 {
                stack.push(u);
            }
        }
        // Neighbours in counter-clockwise order.
        for (v, list) in adj.iter_mut().enumerate() {
            let p = verts[v];
            list.sort_by(|a, b| {
                let (da, db) = (verts[*a] - p, verts[*b] - p);
                da.y.atan2(da.x).total_cmp(&db.y.atan2(db.x))
            });
        }
        // Walk every directed edge once, always taking the sharpest turn
        // to the left: each walk goes round one face.
        let mut used: std::collections::HashSet<(usize, usize)> = std::collections::HashSet::new();
        let mut faces = Vec::new();
        for v0 in 0..verts.len() {
            for &v1 in &adj[v0] {
                if used.contains(&(v0, v1)) {
                    continue;
                }
                let mut loop_pts = Vec::new();
                let (mut u, mut v) = (v0, v1);
                let mut guard = 0;
                loop {
                    used.insert((u, v));
                    loop_pts.push(verts[u]);
                    let list = &adj[v];
                    let k = list.iter().position(|&x| x == u).unwrap_or(0);
                    let w = list[(k + list.len() - 1) % list.len()];
                    (u, v) = (v, w);
                    guard += 1;
                    if (u, v) == (v0, v1) || guard > edges.len() * 2 + 2 {
                        break;
                    }
                }
                if loop_pts.len() >= 3 {
                    let a = area(&loop_pts);
                    let (lo, hi) = loop_pts.iter().fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
                    faces.push(Face { pts: loop_pts, area: a, lo, hi });
                }
            }
        }
        Regions { faces, ax, ay, n, z }
    }

    /// Loops of the area around `p` (outline first, then islands).
    pub fn boundary(&self, p: DVec3) -> Option<Vec<Vec<DVec3>>> {
        let q = to2(p, self.ax, self.ay);
        let outer = self.faces.iter().filter(|f| f.area > 0.0 && f.contains(q)).min_by(|a, b| a.area.total_cmp(&b.area))?;
        // Islands: separate groups of lines inside it.
        let cands: Vec<&Face> = self.faces.iter().filter(|f| f.area < 0.0 && -f.area < outer.area && !f.contains(q) && inside(f.pts[0], &outer.pts) && !outer.pts.contains(&f.pts[0])).collect();
        let mut loops = vec![&outer.pts];
        for c in &cands {
            // Skip islands inside other islands (they would be filled again).
            let nested = cands.iter().any(|o| -o.area > -c.area && o.contains(c.pts[0]));
            if !nested {
                loops.push(&c.pts);
            }
        }
        let to3 = |v: &DVec2| self.ax * v.x + self.ay * v.y + self.n * self.z;
        Some(loops.into_iter().map(|l| l.iter().map(to3).collect()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{EntColor, Entity, PolyVertex};

    fn square(x: f64, y: f64, s: f64) -> Geom {
        let pts = [(x, y), (x + s, y), (x + s, y + s), (x, y + s)];
        Geom::Polyline { verts: pts.iter().map(|(a, b)| PolyVertex { pos: DVec3::new(*a, *b, 0.0), bulge: 0.0 }).collect(), normal: DVec3::Z, closed: true }
    }

    #[test]
    fn finds_boundary_with_island() {
        let mut d = Document::default();
        for g in [square(0.0, 0.0, 100.0), square(40.0, 40.0, 20.0), square(45.0, 45.0, 5.0)] {
            d.entities.push(Entity::new(0, EntColor::ByLayer, g));
        }
        let loops = find_boundary(&d, DVec3::new(10.0, 10.0, 0.0), DVec3::Z).unwrap();
        assert_eq!(loops.len(), 2, "outer + direct island only");
        let h = new_hatch(loops, DVec3::Z, "ANSI31", 1.0, 0.0);
        assert!((hatch_area(&h) - (10000.0 - 400.0)).abs() < 1e-6);
        let l = layout(&h);
        assert!(!l.strokes.is_empty());
        // No hatch line passes through the island's middle.
        for s in &l.strokes {
            let (a, b) = (s[0], s[1]);
            for k in 1..20 {
                let p = a.lerp(b, k as f64 / 20.0);
                assert!(!(p.x > 41.0 && p.x < 59.0 && p.y > 41.0 && p.y < 59.0), "{p}");
            }
        }
        let solid = layout(&new_hatch(vec![h.loops[0].clone()], DVec3::Z, "SOLID", 1.0, 0.0));
        let a: f64 = solid.tris.iter().map(|t| (t[1] - t[0]).cross(t[2] - t[0]).length() / 2.0).sum();
        assert!((a - 10000.0).abs() < 1e-3);
    }

    fn add(d: &mut Document, g: Geom) {
        d.entities.push(Entity::new(0, EntColor::ByLayer, g));
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> Geom {
        Geom::Line(DVec3::new(a.0, a.1, 0.0), DVec3::new(b.0, b.1, 0.0))
    }

    fn loop_area(l: &[DVec3]) -> f64 {
        area(&l.iter().map(|p| p.truncate()).collect::<Vec<_>>()).abs()
    }

    #[test]
    fn finds_area_between_crossing_lines() {
        // A # shape: the middle square is enclosed by four overshooting lines,
        // with a loose line poking into it and one touching end to end.
        let mut d = Document::default();
        for g in [line((0.0, 10.0), (40.0, 10.0)), line((0.0, 30.0), (40.0, 30.0)), line((10.0, 0.0), (10.0, 40.0)), line((30.0, 0.0), (30.0, 40.0)), line((10.0, 20.0), (18.0, 20.0))] {
            add(&mut d, g);
        }
        let loops = find_boundary(&d, DVec3::new(25.0, 25.0, 0.0), DVec3::Z).unwrap();
        assert_eq!(loops.len(), 1);
        assert!((loop_area(&loops[0]) - 400.0).abs() < 1e-6, "{}", loop_area(&loops[0]));
        // Outside every closed area.
        assert!(find_boundary(&d, DVec3::new(5.0, 5.0, 0.0), DVec3::Z).is_none());
    }

    #[test]
    fn finds_area_bounded_by_line_and_arc() {
        let mut d = Document::default();
        add(&mut d, line((0.0, 0.0), (20.0, 0.0)));
        add(&mut d, Geom::Arc { center: DVec3::new(10.0, 0.0, 0.0), radius: 10.0, start: 0.0, end: std::f64::consts::PI, normal: DVec3::Z });
        // A circle inside is an island.
        add(&mut d, Geom::Circle { center: DVec3::new(10.0, 4.0, 0.0), radius: 2.0, normal: DVec3::Z });
        let loops = find_boundary(&d, DVec3::new(3.0, 1.0, 0.0), DVec3::Z).unwrap();
        assert_eq!(loops.len(), 2);
        let half = std::f64::consts::PI * 50.0;
        assert!((loop_area(&loops[0]) - half).abs() < half * 0.01);
        // Inside the island, the island itself is the area.
        let inner = find_boundary(&d, DVec3::new(10.0, 4.0, 0.0), DVec3::Z).unwrap();
        assert_eq!(inner.len(), 1);
        assert!((loop_area(&inner[0]) - std::f64::consts::PI * 4.0).abs() < 0.1);
    }
}
