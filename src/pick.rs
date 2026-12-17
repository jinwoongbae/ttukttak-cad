//! Screen-space picking, window selection and object snaps.

use crate::doc::{Document, Geom};
use crate::geom::{self, Prim};
use glam::{DMat4, DVec2, DVec3, DVec4};

/// Per-entity tessellation and primitives, rebuilt when the document changes.
#[derive(Default)]
pub struct GeomCache {
    pub strips: Vec<Vec<Vec<DVec3>>>,
    pub prims: Vec<Vec<Prim>>,
    /// Filled text glyphs (TrueType).
    pub fills: Vec<Vec<[DVec3; 3]>>,
    /// Areas that pick by their inside (text boxes, hatch boundaries).
    pub regions: Vec<Vec<Vec<DVec3>>>,
    /// Inserts: which strips and fills belong to which piece, with that
    /// piece's own layer and colour. Empty for other entities.
    pub parts: Vec<Vec<Part>>,
    /// Lines as drawn, where a linetype breaks them into dashes; `None`
    /// draws `strips` (which picking and snapping always use).
    pub drawn: Vec<Option<Vec<Vec<DVec3>>>>,
    /// Wipeouts and images: painted over everything drawn before them.
    pub covers: Vec<Option<Cover>>,
}

/// An area painted over what was drawn before it.
#[derive(Clone)]
pub enum Cover {
    /// Background colour.
    Wipe(Vec<[DVec3; 3]>),
    /// A picture from a file, as triangles with texture coordinates.
    /// A linked file, or a picture carried in the drawing with its key.
    Picture { path: String, embedded: Option<(u64, std::sync::Arc<image::RgbaImage>)>, tris: Vec<[(DVec3, [f32; 2]); 3]> },
}

/// The cover of a wipeout or image.
pub fn cover(g: &Geom) -> Option<Cover> {
    match g {
        Geom::Wipeout(pts) => {
            let n = crate::geom::polygon_normal(pts);
            let (ax, ay) = geom::plane_axes(n);
            let o = *pts.first()?;
            let flat: Vec<DVec2> = pts.iter().map(|p| DVec2::new((*p - o).dot(ax), (*p - o).dot(ay))).collect();
            let back = |q: DVec2| o + ax * q.x + ay * q.y;
            Some(Cover::Wipe(crate::hatch::fill(&[flat]).into_iter().map(|t| t.map(back)).collect()))
        }
        Geom::Image(img) => {
            let tris = crate::hatch::fill(&[img.clip_pixels()]).into_iter().map(|t| t.map(|q| (img.at(q), img.uv(q)))).collect();
            Some(Cover::Picture { path: img.path.clone(), embedded: img.embedded(), tris })
        }
        _ => None,
    }
}

/// Whether a geometry's outline is drawn, by the drawing's frame settings.
fn frame_shown(doc: &Document, g: &Geom) -> bool {
    match g {
        Geom::Wipeout(_) => doc.wipeout_frame,
        Geom::Image(_) => doc.image_frame,
        _ => true,
    }
}

/// One piece of an insert: a range of its strips and fills.
pub struct Part {
    pub strips: std::ops::Range<usize>,
    pub fills: std::ops::Range<usize>,
    /// Into `drawn` when the insert has dashed pieces.
    pub drawn: std::ops::Range<usize>,
    pub layer: usize,
    pub color: crate::doc::EntColor,
    pub cover: Option<Cover>,
}

/// Lines, filled triangles and pick areas of one geometry.
type Shape = (Vec<Vec<DVec3>>, Vec<[DVec3; 3]>, Vec<Vec<DVec3>>);

fn shape(g: &Geom) -> Shape {
    match g {
        Geom::Text(t) => {
            let l = crate::text::layout(t);
            let r = vec![l.corners.to_vec()];
            (l.strokes, l.tris, r)
        }
        Geom::AttDef(a) => {
            let l = crate::text::layout(&a.tag_text());
            let r = vec![l.corners.to_vec()];
            (l.strokes, l.tris, r)
        }
        Geom::Dim(d) => {
            let l = crate::dim::layout(d);
            let r = vec![l.corners.to_vec()];
            (l.strokes, l.tris, r)
        }
        Geom::Hatch(h) => {
            let l = crate::hatch::layout(h);
            (l.strokes, l.tris, h.loops.clone())
        }
        Geom::Tolerance(t) => {
            let l = crate::tolerance::layout(t);
            let r = vec![l.corners.to_vec()];
            (l.strokes, l.tris, r)
        }
        g @ (Geom::Image(_) | Geom::Wipeout(_)) => {
            let s = geom::strips(g);
            let r = s.clone();
            (s, Vec::new(), r)
        }
        g => (geom::strips(g), Vec::new(), Vec::new()),
    }
}

/// Whether a geometry's lines take a linetype (annotation and fills don't).
fn takes_linetype(g: &Geom) -> bool {
    matches!(g, Geom::Line(..) | Geom::Circle { .. } | Geom::Arc { .. } | Geom::Polyline { .. } | Geom::Ellipse(_) | Geom::Spline(_))
}

/// `strips` cut into dashes, or a copy of them where they draw solid.
fn dashed(strips: &[Vec<DVec3>], pattern: Option<&[f64]>, scale: f64) -> (Vec<Vec<DVec3>>, bool) {
    let mut out = Vec::new();
    let mut any = false;
    for s in strips {
        if pattern.is_some_and(|p| crate::linetype::dash(s, p, scale, &mut out)) {
            any = true;
        } else {
            out.push(s.clone());
        }
    }
    (out, any)
}

impl GeomCache {
    pub fn build(doc: &Document) -> Self {
        Self::build_for(doc, &doc.entities)
    }

    /// The cache for `ents`, drawn with `doc`'s layers and linetypes (the
    /// model while a sheet is shown).
    pub fn build_for(doc: &Document, ents: &[crate::doc::Entity]) -> Self {
        let mut c = GeomCache::default();
        for e in ents {
            let mut parts = Vec::new();
            let mut drawn: Vec<Vec<DVec3>> = Vec::new();
            let mut any_dash = false;
            let (strips, fills, regions, prims) = match &e.geom {
                Geom::Insert(ins) => {
                    let (mut strips, mut fills, mut regions, mut prims) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
                    for leaf in crate::block::leaves(ins) {
                        let (s, f, r) = shape(&leaf.geom);
                        let layer = leaf.layer.unwrap_or(e.layer);
                        let inherit = leaf.color == crate::doc::EntColor::ByBlock || (leaf.color == crate::doc::EntColor::ByLayer && leaf.layer.is_none());
                        let color = if inherit { e.color } else { leaf.color };
                        let pattern = if !takes_linetype(&leaf.geom) {
                            None
                        } else if leaf.linetype.eq_ignore_ascii_case("BYBLOCK") {
                            doc.pattern(&e.linetype, e.layer)
                        } else {
                            doc.pattern(&leaf.linetype, layer)
                        };
                        let (mut d, mut dashed_any) = dashed(&s, pattern, doc.ltscale * e.ltscale * leaf.ltscale);
                        if !frame_shown(doc, &leaf.geom) {
                            d.clear();
                            dashed_any = true;
                        }
                        any_dash |= dashed_any;
                        parts.push(Part {
                            strips: strips.len()..strips.len() + s.len(),
                            fills: fills.len()..fills.len() + f.len(),
                            drawn: drawn.len()..drawn.len() + d.len(),
                            layer,
                            color,
                            cover: cover(&leaf.geom),
                        });
                        drawn.extend(d);
                        strips.extend(s);
                        fills.extend(f);
                        regions.extend(r);
                        prims.extend(geom::prims(&leaf.geom));
                    }
                    (strips, fills, regions, prims)
                }
                g @ (Geom::Text(_) | Geom::AttDef(_) | Geom::Dim(_) | Geom::Hatch(_) | Geom::Tolerance(_)) => {
                    let (s, f, r) = shape(g);
                    (s, f, r, Vec::new())
                }
                g @ (Geom::Image(_) | Geom::Wipeout(_)) => {
                    let (s, f, r) = shape(g);
                    if !frame_shown(doc, g) {
                        any_dash = true;
                    }
                    (s, f, r, geom::prims(g))
                }
                g => {
                    let s = geom::strips(g);
                    if takes_linetype(g)
                        && let Some(p) = doc.pattern(&e.linetype, e.layer)
                    {
                        let (d, a) = dashed(&s, Some(p), doc.ltscale * e.ltscale);
                        drawn = d;
                        any_dash = a;
                    }
                    (s, Vec::new(), Vec::new(), geom::prims(g))
                }
            };
            c.drawn.push(any_dash.then_some(drawn));
            c.covers.push(cover(&e.geom));
            c.strips.push(strips);
            c.fills.push(fills);
            c.regions.push(regions);
            c.prims.push(prims);
            c.parts.push(parts);
        }
        c
    }
}

fn point_in_poly(p: DVec2, l: &[DVec2]) -> bool {
    let mut c = false;
    for i in 0..l.len() {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            c = !c;
        }
    }
    c
}

#[allow(dead_code)]
fn point_in_quad(s: DVec2, q: &[DVec2; 4]) -> bool {
    let mut sign = 0.0;
    for k in 0..4 {
        let (a, b) = (q[k], q[(k + 1) % 4]);
        let c = (b - a).perp_dot(s - a);
        if c.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = c.signum();
        } else if c.signum() != sign {
            return false;
        }
    }
    true
}

/// World <-> screen mapping for one viewport.
#[derive(Clone, Copy)]
pub struct Projector {
    pub vp: DMat4,
    inv: DMat4,
    /// Viewport rectangle in screen points.
    pub min: DVec2,
    pub size: DVec2,
}

impl Projector {
    pub fn new(vp: DMat4, min: DVec2, size: DVec2) -> Self {
        Projector { vp, inv: vp.inverse(), min, size }
    }

    pub fn to_screen(&self, p: DVec3) -> Option<DVec2> {
        let c = self.vp * p.extend(1.0);
        if c.w <= 1e-12 {
            return None;
        }
        let ndc = c.truncate() / c.w;
        Some(DVec2::new(self.min.x + (ndc.x + 1.0) * 0.5 * self.size.x, self.min.y + (1.0 - ndc.y) * 0.5 * self.size.y))
    }

    /// Ray through a screen point: (origin, direction).
    pub fn ray(&self, s: DVec2) -> (DVec3, DVec3) {
        let x = (s.x - self.min.x) / self.size.x * 2.0 - 1.0;
        let y = 1.0 - (s.y - self.min.y) / self.size.y * 2.0;
        let un = |z: f64| {
            let v = self.inv * DVec4::new(x, y, z, 1.0);
            v.truncate() / v.w
        };
        let (a, b) = (un(0.0), un(1.0));
        (a, (b - a).normalize())
    }

    /// Where the ray through `s` meets the plane through `origin` with normal `n`.
    pub fn on_plane(&self, s: DVec2, origin: DVec3, n: DVec3) -> Option<DVec3> {
        let (o, d) = self.ray(s);
        let den = d.dot(n);
        if den.abs() < 1e-9 {
            return None;
        }
        let t = (origin - o).dot(n) / den;
        Some(o + d * t)
    }

    /// World units per screen point near `p`.
    pub fn world_per_px(&self, p: DVec3) -> f64 {
        let Some(s) = self.to_screen(p) else { return 1.0 };
        let (o, d) = self.ray(s + DVec2::new(1.0, 0.0));
        // Distance from p to the neighbouring pixel's ray.
        let v = p - o;
        (v - d * v.dot(d)).length().max(1e-12)
    }
}

fn seg_dist(p: DVec2, a: DVec2, b: DVec2) -> (f64, f64) {
    let d = b - a;
    let t = ((p - a).dot(d) / d.length_squared().max(1e-30)).clamp(0.0, 1.0);
    (p.distance(a + d * t), t)
}

/// Screen distance from `s` to entity `i`, with the nearest world point.
pub fn entity_distance(doc: &Document, cache: &GeomCache, proj: &Projector, i: usize, s: DVec2) -> Option<(f64, DVec3)> {
    let mut best: Option<(f64, DVec3)> = None;
    if let Geom::Point(p) = doc.entities[i].geom {
        let q = proj.to_screen(p)?;
        return Some((q.distance(s), p));
    }
    let regions = cache.regions.get(i).map(Vec::as_slice).unwrap_or(&[]);
    if !regions.is_empty() {
        let loops: Vec<Vec<DVec2>> = regions.iter().map(|l| l.iter().filter_map(|p| proj.to_screen(*p)).collect()).collect();
        let anchor = regions[0].first().copied().unwrap_or(DVec3::ZERO);
        if loops.iter().filter(|l| l.len() >= 3 && point_in_poly(s, l)).count() % 2 == 1 {
            return Some((0.0, anchor));
        }
        for (l, w) in loops.iter().zip(regions) {
            for k in 0..l.len().min(w.len()) {
                let (d, t) = seg_dist(s, l[k], l[(k + 1) % l.len()]);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, w[k].lerp(w[(k + 1) % w.len()], t)));
                }
            }
        }
        if matches!(doc.entities[i].geom, Geom::Hatch(_)) {
            return best;
        }
    }
    for strip in &cache.strips[i] {
        let mut prev: Option<(DVec2, DVec3)> = None;
        for &p in strip {
            let q = proj.to_screen(p);
            if let (Some((qa, pa)), Some(qb)) = (prev, q) {
                let (d, t) = seg_dist(s, qa, qb);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, pa.lerp(p, t)));
                }
            }
            prev = q.map(|q| (q, p));
        }
    }
    // Solids: anywhere on their faces.
    if let Geom::Solid(sol) = &doc.entities[i].geom
        && best.is_none_or(|b| b.0 > 0.0)
    {
        let m = &sol.mesh;
        for t in &m.tris {
            let w = t.map(|k| m.pos[k as usize]);
            let (Some(a), Some(b), Some(c)) = (proj.to_screen(w[0]), proj.to_screen(w[1]), proj.to_screen(w[2])) else { continue };
            let (d1, d2, d3) = ((b - a).perp_dot(s - a), (c - b).perp_dot(s - b), (a - c).perp_dot(s - c));
            if (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0) {
                let area = (b - a).perp_dot(c - a);
                let p = if area.abs() > 1e-12 { (w[0] * d2 + w[1] * d3 + w[2] * d1) / area } else { w[0] };
                return Some((0.0, p));
            }
        }
    }
    best
}

/// Topmost visible entity within `aperture` points of `s`.
pub fn pick(doc: &Document, cache: &GeomCache, proj: &Projector, s: DVec2, aperture: f64) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for i in 0..doc.entities.len() {
        if !doc.is_visible(i) {
            continue;
        }
        if let Some((d, _)) = entity_distance(doc, cache, proj, i, s)
            && d <= aperture
            && best.is_none_or(|b| d <= b.0)
        {
            best = Some((d, i));
        }
    }
    best.map(|b| b.1)
}

/// Entities selected by a screen rectangle. `crossing` also takes entities
/// that merely touch it; otherwise they must lie fully inside.
pub fn in_rect(doc: &Document, cache: &GeomCache, proj: &Projector, a: DVec2, b: DVec2, crossing: bool) -> Vec<usize> {
    let (lo, hi) = (a.min(b), a.max(b));
    let inside = |q: DVec2| q.x >= lo.x && q.x <= hi.x && q.y >= lo.y && q.y <= hi.y;
    let mut out = Vec::new();
    for i in 0..doc.entities.len() {
        if !doc.is_visible(i) {
            continue;
        }
        let pts: Vec<Option<DVec2>> = match &doc.entities[i].geom {
            Geom::Point(p) => vec![proj.to_screen(*p)],
            Geom::Text(_) | Geom::Hatch(_) | Geom::Tolerance(_) => cache.regions[i].iter().flatten().map(|p| proj.to_screen(*p)).collect(),
            Geom::Solid(sol) => sol.mesh.pos.iter().map(|p| proj.to_screen(*p)).collect(),
            _ => cache.strips[i].iter().flatten().map(|p| proj.to_screen(*p)).collect(),
        };
        if pts.is_empty() {
            continue;
        }
        let hit = if crossing {
            pts.iter().flatten().any(|q| inside(*q))
                || cache.regions[i].iter().any(|l| {
                    (0..l.len()).any(|k| match (proj.to_screen(l[k]), proj.to_screen(l[(k + 1) % l.len()])) {
                        (Some(p), Some(q)) => seg_hits_rect(p, q, lo, hi),
                        _ => false,
                    })
                })
                || (!matches!(doc.entities[i].geom, Geom::Hatch(_)) && cache.strips[i].iter().any(|s| {
                    s.windows(2).any(|w| match (proj.to_screen(w[0]), proj.to_screen(w[1])) {
                        (Some(p), Some(q)) => seg_hits_rect(p, q, lo, hi),
                        _ => false,
                    })
                }))
        } else {
            pts.iter().all(|q| q.is_some_and(inside))
        };
        if hit {
            out.push(i);
        }
    }
    out
}

fn seg_hits_rect(p: DVec2, q: DVec2, lo: DVec2, hi: DVec2) -> bool {
    // Liang-Barsky clip.
    let d = q - p;
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    for (pv, dv, l, h) in [(p.x, d.x, lo.x, hi.x), (p.y, d.y, lo.y, hi.y)] {
        if dv.abs() < 1e-12 {
            if pv < l || pv > h {
                return false;
            }
        } else {
            let (mut a, mut b) = ((l - pv) / dv, (h - pv) / dv);
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            t0 = t0.max(a);
            t1 = t1.min(b);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Object snaps

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapKind {
    End,
    Mid,
    Center,
    Quadrant,
    Intersection,
    Perpendicular,
    Node,
    Insertion,
    Nearest,
}

impl SnapKind {
    pub fn label(self) -> &'static str {
        match self {
            SnapKind::End => "끝점",
            SnapKind::Mid => "중간점",
            SnapKind::Center => "중심",
            SnapKind::Quadrant => "사분점",
            SnapKind::Intersection => "교차점",
            SnapKind::Perpendicular => "수직",
            SnapKind::Node => "노드",
            SnapKind::Insertion => "삽입점",
            SnapKind::Nearest => "근처점",
        }
    }

    /// Lower wins when two snaps are about equally close.
    fn rank(self) -> f64 {
        match self {
            SnapKind::End | SnapKind::Node | SnapKind::Insertion => 0.0,
            SnapKind::Intersection => 0.5,
            SnapKind::Mid => 1.0,
            SnapKind::Center => 1.5,
            SnapKind::Quadrant => 2.0,
            SnapKind::Perpendicular => 3.0,
            SnapKind::Nearest => 100.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Snap {
    pub kind: SnapKind,
    pub p: DVec3,
}

/// Best object snap near screen point `s`.
pub fn snap(doc: &Document, cache: &GeomCache, proj: &Projector, s: DVec2, aperture: f64, base: Option<DVec3>) -> Option<Snap> {
    let mut cands: Vec<(f64, usize)> = (0..doc.entities.len())
        .filter(|&i| doc.is_visible(i))
        .filter_map(|i| entity_distance(doc, cache, proj, i, s).filter(|(d, _)| *d <= aperture).map(|(d, _)| (d, i)))
        .collect();
    cands.sort_by(|a, b| a.0.total_cmp(&b.0));
    cands.truncate(24);

    let mut pts: Vec<Snap> = Vec::new();
    let mut add = |kind, p| pts.push(Snap { kind, p });
    for &(_, i) in &cands {
        match &doc.entities[i].geom {
            Geom::Point(p) => add(SnapKind::Node, *p),
            Geom::Text(t) => add(SnapKind::Insertion, t.pos),
            Geom::Tolerance(t) => add(SnapKind::Insertion, t.pos),
            Geom::Insert(ins) => {
                add(SnapKind::Insertion, ins.pos);
                for pr in &cache.prims[i] {
                    if !matches!(pr, Prim::Arc { sweep, .. } if sweep.abs() >= std::f64::consts::TAU - 1e-9) {
                        add(SnapKind::End, pr.arc_point(0.0));
                        add(SnapKind::End, pr.arc_point(1.0));
                    }
                }
            }
            Geom::Ellipse(e) => {
                add(SnapKind::Center, e.center);
                for k in 0..4 {
                    let t = k as f64 * std::f64::consts::FRAC_PI_2;
                    if e.is_closed() || (t - e.start).rem_euclid(std::f64::consts::TAU) <= e.sweep() {
                        add(SnapKind::Quadrant, e.point(t));
                    }
                }
                if !e.is_closed() {
                    add(SnapKind::End, e.point(e.start));
                    add(SnapKind::End, e.point(e.end));
                }
            }
            Geom::Spline(sp) => {
                if let (Some(a), Some(b)) = (cache.strips[i].first().and_then(|s| s.first()), cache.strips[i].first().and_then(|s| s.last())) {
                    add(SnapKind::End, *a);
                    add(SnapKind::End, *b);
                }
                for p in &sp.fit {
                    add(SnapKind::Node, *p);
                }
            }
            Geom::Dim(d) => {
                add(SnapKind::Node, d.a);
                add(SnapKind::Node, d.b);
                if d.kind == crate::doc::DimKind::Angular {
                    add(SnapKind::Node, d.c);
                }
            }
            Geom::Hatch(_) => {}
            Geom::Circle { center, radius, normal } => {
                for k in 0..4 {
                    add(SnapKind::Quadrant, crate::doc::point_on_circle(*center, *radius, *normal, k as f64 * std::f64::consts::FRAC_PI_2));
                }
            }
            g => {
                for p in endpoints(g) {
                    add(SnapKind::End, p);
                }
            }
        }
        let smooth = matches!(doc.entities[i].geom, Geom::Ellipse(_) | Geom::Spline(_));
        for pr in &cache.prims[i] {
            match *pr {
                // Tessellated curves have no meaningful segment midpoints.
                Prim::Seg(..) if smooth => {}
                Prim::Seg(a, b) => add(SnapKind::Mid, (a + b) * 0.5),
                Prim::Arc { sweep, .. } if sweep < std::f64::consts::TAU - 1e-9 => add(SnapKind::Mid, pr.arc_point(0.5)),
                _ => {}
            }
            if let Some(b) = base
                && let Some(p) = geom::perpendicular(pr, b)
                && p.distance(b) > 1e-9
            {
                add(SnapKind::Perpendicular, p);
            }
        }
    }
    // Centres: any circle/arc whose centre is near the cursor.
    for i in 0..doc.entities.len() {
        if !doc.is_visible(i) {
            continue;
        }
        for pr in &cache.prims[i] {
            if let Prim::Arc { c, .. } = pr
                && proj.to_screen(*c).is_some_and(|q| q.distance(s) <= aperture)
            {
                add(SnapKind::Center, *c);
            }
        }
    }
    // Intersections between nearby entities.
    let tol_of = |p: DVec3| proj.world_per_px(p) * 0.5;
    let probe = proj.on_plane(s, DVec3::ZERO, DVec3::Z).unwrap_or(DVec3::ZERO);
    let tol = tol_of(probe).max(1e-9);
    for (k, &(_, i)) in cands.iter().enumerate() {
        for &(_, j) in &cands[k..] {
            for (a_idx, a) in cache.prims[i].iter().enumerate() {
                let start = if i == j { a_idx + 1 } else { 0 };
                for b in &cache.prims[j][start..] {
                    for p in geom::intersect(a, b, tol) {
                        add(SnapKind::Intersection, p);
                    }
                }
            }
        }
    }

    let best = pts
        .iter()
        .filter_map(|sn| proj.to_screen(sn.p).map(|q| (q.distance(s), sn)))
        .filter(|(d, _)| *d <= aperture)
        .min_by(|a, b| (a.0 + a.1.kind.rank() * 2.0).total_cmp(&(b.0 + b.1.kind.rank() * 2.0)))
        .map(|(_, sn)| *sn);
    if best.is_some() {
        return best;
    }
    // Nothing specific: nearest point on the closest entity.
    cands.first().and_then(|&(_, i)| entity_distance(doc, cache, proj, i, s)).map(|(_, p)| Snap { kind: SnapKind::Nearest, p })
}

fn endpoints(g: &Geom) -> Vec<DVec3> {
    match g {
        Geom::Line(a, b) => vec![*a, *b],
        Geom::Arc { center, radius, start, end, normal } => vec![
            crate::doc::point_on_circle(*center, *radius, *normal, *start),
            crate::doc::point_on_circle(*center, *radius, *normal, *end),
        ],
        Geom::Polyline { verts, .. } => verts.iter().map(|v| v.pos).collect(),
        Geom::Mesh(faces) => {
            let mut v: Vec<DVec3> = Vec::new();
            for f in faces.iter().take(512) {
                for p in f.pts {
                    if !v.iter().any(|q| q.distance_squared(p) < 1e-18) {
                        v.push(p);
                    }
                }
            }
            v
        }
        _ => Vec::new(),
    }
}
