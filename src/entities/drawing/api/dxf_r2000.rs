//! DXF writer, R2000 (AC1015) ASCII in code page 949.
//!
//! R2000 keeps what R12 cannot: hatches with their pattern, ellipses,
//! splines, multi-line text and dimensions as dimensions. It needs object
//! handles, owners and the layout objects AutoCAD expects; those come from
//! `r2000_template.dxf`, a minimal empty R2000 drawing whose `{{…}}` marks
//! this writer fills.

use crate::entities::drawing::model::{DimKind, Document, EntColor, Entity, Geom, Hatch, Spline, Text, ocs_axes};
use crate::entities::drawing::api::dxf_write::{Out, encode_cp949, to_ocs};
use glam::{DVec2, DVec3};

const TEMPLATE: &str = include_str!("r2000_template.dxf");
/// Handles fixed by the template.
const MODEL_SPACE: &str = "17";
/// The template's *Paper_Space block record (the first sheet's).
const PAPER_SPACE: &str = "1B";
const LAYER_TABLE: &str = "1";
const LTYPE_TABLE: &str = "2";
const STYLE_TABLE: &str = "5";
const APPID_TABLE: &str = "3";
const DIMSTYLE_TABLE: &str = "4";
const BLOCK_TABLE: &str = "9";
const PLOT_STYLE: &str = "13";
/// The Standard text style keeps its template handle: the multileader
/// style in the objects section points at it.
const STANDARD_STYLE: &str = "29";
const STANDARD_DIMSTYLE: &str = "2B";
/// Our handles start above every handle in the template.
const FIRST_HANDLE: u64 = 0x100;

/// Marks dimensions this program wrote, so reading them back gives
/// editable dimensions instead of the block's lines.
pub const APP: &str = "TTUKTTAK";

struct W {
    next: u64,
    /// Image files the drawing links, in first-use order.
    images: Vec<ImageDef>,
    /// Whether any wipeout was written (its class and settings follow).
    wipeouts: bool,
    /// Underlay definitions: one per file and page, with the entities
    /// that use it.
    underlays: Vec<UnderlayDef>,
    /// Viewports written so far (each takes the next id), and layer
    /// handles by upper-case name for their frozen-layer lists.
    viewports: i64,
    layer_handles: std::collections::HashMap<String, String>,
    /// Entities go in a layout (paper space, group 67).
    paper: bool,
    /// Linetype group 6 and scale 48 of the entity being written.
    lt: Option<String>,
    ltscale: f64,
}

/// An IMAGEDEF object: one per linked file, with a reactor per image.
struct ImageDef {
    path: String,
    handle: String,
    size: [f64; 2],
    /// (reactor handle, image entity handle)
    reactors: Vec<(String, String)>,
}

struct UnderlayDef {
    kind: crate::entities::drawing::underlay::Kind,
    path: String,
    page: String,
    handle: String,
    users: Vec<String>,
}

impl W {
    fn handle(&mut self) -> String {
        let h = format!("{:X}", self.next);
        self.next += 1;
        h
    }
}

fn layer_name(doc: &Document, e: &Entity) -> String {
    doc.layers.get(e.layer).map(|l| l.name.clone()).unwrap_or_else(|| "0".into())
}

/// Entity start: type, handle, owner, layer and colour.
fn head(o: &mut Out, w: &mut W, kind: &str, owner: &str, layer: &str, color: EntColor) -> String {
    let h = w.handle();
    o.g(0, kind);
    o.g(5, &h);
    o.g(330, owner);
    o.g(100, "AcDbEntity");
    if w.paper {
        o.g(67, 1);
    }
    o.g(8, layer);
    match color {
        EntColor::ByLayer => {}
        EntColor::ByBlock => o.g(62, 0),
        EntColor::Color(c) => o.g(62, c.to_aci()),
    }
    if let Some(lt) = &w.lt {
        o.g(6, lt);
    }
    if (w.ltscale - 1.0).abs() > 1e-12 {
        o.f(48, w.ltscale);
    }
    h
}

#[allow(clippy::too_many_arguments)]
fn single_text(o: &mut Out, w: &mut W, owner: &str, layer: &str, color: EntColor, t: &Text, line: &str, pos: DVec3, valign: u8) {
    head(o, w, "TEXT", owner, layer, color);
    text_body(o, t, line, pos, valign);
    o.g(100, "AcDbText");
    if valign != 0 {
        o.g(73, valign);
    }
}

/// The text groups TEXT and ATTRIB share.
fn text_body(o: &mut Out, t: &Text, line: &str, pos: DVec3, valign: u8) {
    o.g(100, "AcDbText");
    let q = to_ocs(pos, t.normal);
    o.p(10, q);
    o.f(40, t.height);
    o.g(1, crate::entities::drawing::text::encode_text_codes(line));
    if t.rotation != 0.0 {
        o.f(50, t.rotation.to_degrees().rem_euclid(360.0));
    }
    if (t.width - 1.0).abs() > 1e-12 {
        o.f(41, t.width);
    }
    if t.oblique != 0.0 {
        o.f(51, t.oblique.to_degrees());
    }
    o.g(7, &t.style);
    if t.flags != 0 {
        o.g(71, t.flags);
    }
    if t.halign != 0 || valign != 0 {
        o.g(72, t.halign);
        o.p(11, q);
    }
    o.normal(t.normal);
}

/// MTEXT content: plain text with its control characters escaped.
fn mtext_content(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\P"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn mtext(o: &mut Out, w: &mut W, owner: &str, layer: &str, color: EntColor, t: &Text) {
    head(o, w, "MTEXT", owner, layer, color);
    o.g(100, "AcDbMText");
    o.p(10, t.pos);
    o.f(40, t.height);
    o.f(41, t.wrap.max(0.0));
    let row = match t.valign {
        3 => 0,
        2 => 1,
        _ => 2,
    };
    o.g(71, row * 3 + t.halign.min(2) as i32 + 1);
    o.g(72, 1);
    // Group 3 carries 250-character chunks, group 1 the rest.
    let content: Vec<char> = mtext_content(&t.text).chars().collect();
    let mut chunks: Vec<String> = content.chunks(250).map(|c| c.iter().collect()).collect();
    let last = chunks.pop().unwrap_or_default();
    for c in chunks {
        o.g(3, c);
    }
    o.g(1, last);
    o.g(7, &t.style);
    o.normal(t.normal);
    let (ax, ay) = ocs_axes(t.normal);
    o.p(11, ax * t.rotation.cos() + ay * t.rotation.sin());
    o.g(73, 1);
    o.f(44, t.spacing);
}

/// The pattern lines as DXF stores them: scaled, rotated and placed.
fn pattern_lines(h: &Hatch) -> Vec<(f64, DVec2, DVec2, Vec<f64>)> {
    let (ax, ay) = ocs_axes(h.normal);
    let org = DVec2::new(h.origin.dot(ax), h.origin.dot(ay));
    let rot = |v: DVec2| DVec2::from_angle(h.angle).rotate(v);
    let s = h.scale;
    h.lines.iter().map(|l| (l.angle + h.angle, org + rot(l.base * s), rot(l.offset * s), l.dashes.iter().map(|d| d * s).collect())).collect()
}

fn hatch(o: &mut Out, w: &mut W, owner: &str, layer: &str, color: EntColor, h: &Hatch) {
    let n = h.normal;
    let elev = h.loops.first().and_then(|l| l.first()).map(|p| p.dot(n)).unwrap_or(0.0);
    head(o, w, "HATCH", owner, layer, color);
    o.g(100, "AcDbHatch");
    o.p(10, DVec3::new(0.0, 0.0, elev));
    o.p(210, n);
    o.g(2, &h.pattern);
    o.g(70, if h.solid { 1 } else { 0 });
    o.g(71, 0);
    let loops: Vec<&Vec<DVec3>> = h.loops.iter().filter(|l| l.len() >= 3).collect();
    o.g(91, loops.len());
    for (k, l) in loops.iter().enumerate() {
        // Polyline path; the first is the outer one.
        o.g(92, if k == 0 { 3 } else { 2 });
        o.g(72, 0);
        o.g(73, 1);
        o.g(93, l.len());
        for p in *l {
            let q = to_ocs(*p, n);
            o.f(10, q.x);
            o.f(20, q.y);
        }
        o.g(97, 0);
    }
    o.g(75, 0);
    o.g(76, 1);
    if !h.solid {
        o.f(52, h.angle.to_degrees());
        o.f(41, h.scale);
        o.g(77, 0);
        let lines = pattern_lines(h);
        o.g(78, lines.len());
        for (a, base, off, dashes) in lines {
            o.f(53, a.to_degrees());
            o.f(43, base.x);
            o.f(44, base.y);
            o.f(45, off.x);
            o.f(46, off.y);
            o.g(79, dashes.len());
            for d in dashes {
                o.f(49, d);
            }
        }
    }
    o.g(98, 0);
}

/// A spline AutoCAD accepts: control points with a matching knot vector.
fn spline(o: &mut Out, w: &mut W, owner: &str, layer: &str, color: EntColor, sp: &Spline) {
    let (degree, ctrl, mut knots, weights) = if sp.ctrl.len() >= 2 {
        (sp.degree.clamp(1, sp.ctrl.len() - 1), sp.ctrl.clone(), sp.knots.clone(), sp.weights.clone())
    } else if let Some((d, k, c)) = crate::entities::drawing::geom::interpolate(&sp.fit, sp.closed) {
        // Fit points only: the curve we draw through them.
        (d, c, k, Vec::new())
    } else {
        (1, sp.fit.clone(), Vec::new(), Vec::new())
    };
    if knots.len() != ctrl.len() + degree + 1 {
        // Clamped, uniform.
        let spans = ctrl.len() - degree;
        knots = (0..ctrl.len() + degree + 1).map(|i| i.saturating_sub(degree).min(spans) as f64).collect();
    }
    let rational = weights.len() == ctrl.len() && weights.iter().any(|v| (v - 1.0).abs() > 1e-12);
    let n = plane_normal(&ctrl);
    head(o, w, "SPLINE", owner, layer, color);
    o.g(100, "AcDbSpline");
    o.p(210, n);
    o.g(70, 8 | if sp.closed { 1 } else { 0 } | if rational { 4 } else { 0 });
    o.g(71, degree);
    o.g(72, knots.len());
    o.g(73, ctrl.len());
    o.g(74, 0);
    o.f(42, 1e-10);
    o.f(43, 1e-10);
    for k in &knots {
        o.f(40, *k);
    }
    if rational {
        for v in &weights {
            o.f(41, *v);
        }
    }
    for p in &ctrl {
        o.p(10, *p);
    }
}

/// Normal of the plane the points lie in (Newell's method), +Z if none.
fn plane_normal(pts: &[DVec3]) -> DVec3 {
    let mut n = DVec3::ZERO;
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        n += DVec3::new((a.y - b.y) * (a.z + b.z), (a.z - b.z) * (a.x + b.x), (a.x - b.x) * (a.y + b.y));
    }
    let n = n.normalize_or(DVec3::Z);
    if n.z < 0.0 { -n } else { n }
}

struct AnonBlock {
    name: String,
    record: String,
    body: Out,
    base: DVec3,
    anonymous: bool,
}

/// Blocks going into the file: the drawing's own, then one per dimension.
struct Blocks {
    list: Vec<AnonBlock>,
    /// Written name of each block definition, by address.
    names: std::collections::HashMap<usize, String>,
    dims: usize,
}

fn block_key(b: &std::sync::Arc<crate::entities::drawing::model::Block>) -> usize {
    std::sync::Arc::as_ptr(b) as usize
}

/// Every block definition the drawing uses or keeps, nested ones included.
fn all_blocks(doc: &Document) -> Vec<std::sync::Arc<crate::entities::drawing::model::Block>> {
    let mut out: Vec<std::sync::Arc<crate::entities::drawing::model::Block>> = Vec::new();
    fn visit(b: &std::sync::Arc<crate::entities::drawing::model::Block>, out: &mut Vec<std::sync::Arc<crate::entities::drawing::model::Block>>) {
        if out.iter().any(|x| std::sync::Arc::ptr_eq(x, b)) {
            return;
        }
        // Nested blocks first, so definitions come before their use.
        for e in &b.ents {
            if let Geom::Insert(i) = &e.geom {
                visit(&i.block, out);
            }
        }
        out.push(b.clone());
    }
    for b in &doc.blocks {
        visit(b, &mut out);
    }
    // Every space: model and the sheets, wherever each is kept now.
    for e in doc.all_entities() {
        if let Geom::Insert(i) = &e.geom {
            visit(&i.block, &mut out);
        }
    }
    out
}

fn insert(o: &mut Out, w: &mut W, blocks: &mut Blocks, owner: &str, layer: &str, color: EntColor, ins: &crate::entities::drawing::model::Insert) {
    let Some(name) = blocks.names.get(&block_key(&ins.block)).cloned() else { return };
    let h = head(o, w, "INSERT", owner, layer, color);
    o.g(100, "AcDbBlockReference");
    if !ins.attribs.is_empty() {
        o.g(66, 1);
    }
    o.g(2, name);
    o.p(10, to_ocs(ins.pos, ins.normal));
    for (code, v) in [(41, ins.scale.x), (42, ins.scale.y), (43, ins.scale.z)] {
        if (v - 1.0).abs() > 1e-12 {
            o.f(code, v);
        }
    }
    if ins.rotation != 0.0 {
        o.f(50, ins.rotation.to_degrees().rem_euclid(360.0));
    }
    o.normal(ins.normal);
    if ins.attribs.is_empty() {
        return;
    }
    for a in &ins.attribs {
        let t = &a.text;
        head(o, w, "ATTRIB", &h, layer, color);
        text_body(o, t, &t.text, t.pos, t.valign);
        o.g(100, "AcDbAttribute");
        o.g(2, &a.tag);
        o.g(70, if a.invisible { crate::entities::drawing::model::ATT_INVISIBLE } else { 0 });
        if t.valign != 0 {
            o.g(74, t.valign);
        }
    }
    head(o, w, "SEQEND", &h, layer, color);
}

fn dimension(o: &mut Out, w: &mut W, blocks: &mut Blocks, owner: &str, layer: &str, color: EntColor, d: &crate::entities::drawing::model::Dim) {
    // The picture AutoCAD shows until it redraws the dimension itself.
    let name = format!("*D{}", blocks.dims + 1);
    blocks.dims += 1;
    let record = w.handle();
    let mut b = Out(String::new());
    let mut l = crate::entities::drawing::dim::layout(d);
    let t = crate::entities::drawing::dim::text_of(d);
    let tl = crate::entities::drawing::text::layout(&t);
    l.strokes.truncate(l.strokes.len() - tl.strokes.len());
    l.tris.truncate(l.tris.len() - tl.tris.len());
    for s in &l.strokes {
        for seg in s.windows(2) {
            head(&mut b, w, "LINE", &record, "0", EntColor::ByBlock);
            b.g(100, "AcDbLine");
            b.p(10, seg[0]);
            b.p(11, seg[1]);
        }
    }
    for tri in &l.tris {
        let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]).normalize_or(DVec3::Z);
        head(&mut b, w, "SOLID", &record, "0", EntColor::ByBlock);
        b.g(100, "AcDbTrace");
        for (k, p) in [tri[0], tri[1], tri[2], tri[2]].iter().enumerate() {
            b.p(10 + k as i32, to_ocs(*p, n));
        }
        b.normal(n);
    }
    single_text(&mut b, w, &record, "0", EntColor::ByBlock, &t, &t.text, t.pos, t.valign);
    blocks.list.push(AnonBlock { name: name.clone(), record, body: b, base: DVec3::ZERO, anonymous: true });

    head(o, w, "DIMENSION", owner, layer, color);
    o.g(100, "AcDbDimension");
    o.g(2, &name);
    let radial = crate::entities::drawing::dim::radial_points(d);
    let def = match d.kind {
        DimKind::Diameter => radial.1,
        DimKind::Radius => d.a,
        _ => d.at,
    };
    o.p(10, def);
    o.p(11, crate::entities::drawing::dim::text_middle(d));
    // Bit 32: the block belongs to this dimension alone.
    o.g(70, d.kind.dxf() | 32);
    o.g(71, 5);
    if !d.text.is_empty() {
        o.g(1, &d.text);
    }
    o.g(3, "Standard");
    o.normal(d.normal);
    match d.kind {
        DimKind::Linear | DimKind::Aligned => {
            o.g(100, "AcDbAlignedDimension");
            o.p(13, d.a);
            o.p(14, d.b);
            if d.kind == DimKind::Linear {
                o.f(50, d.angle.to_degrees());
                o.g(100, "AcDbRotatedDimension");
            }
        }
        DimKind::Diameter | DimKind::Radius => {
            o.g(100, if d.kind == DimKind::Diameter { "AcDbDiametricDimension" } else { "AcDbRadialDimension" });
            o.p(15, radial.0);
            o.f(40, radial.2);
        }
        DimKind::Angular => {
            o.g(100, "AcDb3PointAngularDimension");
            o.p(13, d.a);
            o.p(14, d.b);
            o.p(15, d.c);
        }
    }
    // Per-dimension sizes, as AutoCAD keeps style overrides.
    let h = d.height;
    o.g(1001, "ACAD");
    o.g(1000, "DSTYLE");
    o.g(1002, "{");
    for (var, v) in [(140, h), (41, h), (42, h * 0.35), (44, h * 0.7), (147, h * 0.1)] {
        o.g(1070, var);
        o.f(1040, v);
    }
    o.g(1002, "}");
    // Everything needed to get the same dimension back.
    o.g(1001, APP);
    o.f(1040, h);
    o.f(1040, d.angle);
    o.g(1070, d.kind.dxf());
    for p in [d.a, d.b, d.c, d.at] {
        o.f(1010, p.x);
        o.f(1020, p.y);
        o.f(1030, p.z);
    }
}

fn polyface(o: &mut Out, w: &mut W, owner: &str, layer: &str, color: EntColor, faces: &[crate::entities::drawing::model::MeshFace]) {
    let mut verts: Vec<DVec3> = Vec::new();
    let mut index = |p: DVec3| -> i64 {
        if let Some(i) = verts.iter().position(|q| q.distance_squared(p) < 1e-20) {
            return i as i64 + 1;
        }
        verts.push(p);
        verts.len() as i64
    };
    let recs: Vec<Vec<i64>> = faces
        .iter()
        .map(|f| {
            let n = if f.is_triangle() { 3 } else { 4 };
            (0..n)
                .map(|k| {
                    let bit = if n == 3 && k == 2 { 3 } else { k };
                    let i = index(f.pts[k]);
                    if f.hidden & (1 << bit) != 0 { -i } else { i }
                })
                .collect()
        })
        .collect();
    let pl = head(o, w, "POLYLINE", owner, layer, color);
    o.g(100, "AcDbPolyFaceMesh");
    o.g(66, 1);
    o.p(10, DVec3::ZERO);
    o.g(70, 64);
    o.g(71, verts.len());
    o.g(72, recs.len());
    for p in &verts {
        head(o, w, "VERTEX", &pl, layer, color);
        o.g(100, "AcDbVertex");
        o.g(100, "AcDbPolyFaceMeshVertex");
        o.p(10, *p);
        o.g(70, 192);
    }
    for r in &recs {
        head(o, w, "VERTEX", &pl, layer, color);
        o.g(100, "AcDbFaceRecord");
        o.p(10, DVec3::ZERO);
        o.g(70, 128);
        for (k, i) in r.iter().enumerate() {
            o.g(71 + k as i32, i);
        }
    }
    head(o, w, "SEQEND", &pl, layer, color);
}

/// The groups IMAGE and WIPEOUT share.
#[allow(clippy::too_many_arguments)]
fn raster_body(o: &mut Out, pos: DVec3, u: DVec3, v: DVec3, size: [f64; 2], def: &str, reactor: &str, clip: Option<&[DVec2]>) {
    o.g(90, 0);
    o.p(10, pos);
    o.f(11, u.x);
    o.f(21, u.y);
    o.f(31, u.z);
    o.f(12, v.x);
    o.f(22, v.y);
    o.f(32, v.z);
    o.f(13, size[0]);
    o.f(23, size[1]);
    o.g(340, def);
    // Show, show when not aligned with the screen, use the clip.
    o.g(70, if clip.is_some() { 7 } else { 3 });
    o.g(280, if clip.is_some() { 1 } else { 0 });
    o.g(281, 50);
    o.g(282, 50);
    o.g(283, 0);
    o.g(360, reactor);
    let rect = vec![DVec2::splat(-0.5), DVec2::new(size[0] - 0.5, size[1] - 0.5)];
    let (kind, pts): (i32, Vec<DVec2>) = match clip {
        Some(c) if c.len() > 2 => {
            // A polygon clip is closed: its first point again at the end.
            let mut c = c.to_vec();
            if c.first() != c.last() {
                c.push(c[0]);
            }
            (2, c)
        }
        Some(c) if c.len() == 2 => (1, c.to_vec()),
        _ => (1, rect),
    };
    o.g(71, kind);
    o.g(91, pts.len());
    for p in pts {
        o.f(14, p.x);
        o.f(24, p.y);
    }
}

/// CLASSES entries, root dictionary entries and objects for the images
/// and wipeouts written.
fn raster_objects(w: &mut W, doc: &Document) -> (String, String, String) {
    let mut classes = Out(String::new());
    let mut root = Out(String::new());
    let mut objs = Out(String::new());
    let class = |o: &mut Out, name: &str, cpp: &str, app: &str, flags: i32, entity: bool| {
        o.g(0, "CLASS");
        o.g(1, name);
        o.g(2, cpp);
        o.g(3, app);
        o.g(90, flags);
        o.g(280, 0);
        o.g(281, if entity { 1 } else { 0 });
    };
    if !w.images.is_empty() {
        class(&mut classes, "IMAGE", "AcDbRasterImage", "ISM", 127, true);
        class(&mut classes, "IMAGEDEF", "AcDbRasterImageDef", "ISM", 0, false);
        class(&mut classes, "IMAGEDEF_REACTOR", "AcDbRasterImageDefReactor", "ISM", 1, false);
        class(&mut classes, "RASTERVARIABLES", "AcDbRasterVariables", "ISM", 0, false);
        let dict = w.handle();
        let vars = w.handle();
        root.g(3, "ACAD_IMAGE_DICT");
        root.g(350, &dict);
        root.g(3, "ACAD_IMAGE_VARS");
        root.g(350, &vars);
        objs.g(0, "DICTIONARY");
        objs.g(5, &dict);
        objs.g(330, "A");
        objs.g(100, "AcDbDictionary");
        objs.g(281, 1);
        let mut used = std::collections::HashSet::new();
        for d in &w.images {
            // Entry names: the file name without its folder, made unique.
            let stem = std::path::Path::new(&d.path.replace('\\', "/")).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "IMAGE".into());
            let mut name = stem.clone();
            let mut k = 1;
            while !used.insert(name.to_uppercase()) {
                k += 1;
                name = format!("{stem}_{k}");
            }
            objs.g(3, name);
            objs.g(350, &d.handle);
        }
        objs.g(0, "RASTERVARIABLES");
        objs.g(5, &vars);
        objs.g(330, "A");
        objs.g(100, "AcDbRasterVariables");
        objs.g(90, 0);
        objs.g(70, if doc.image_frame { 1 } else { 0 });
        objs.g(71, 1);
        objs.g(72, 0);
        for d in &w.images {
            objs.g(0, "IMAGEDEF");
            objs.g(5, &d.handle);
            objs.g(102, "{ACAD_REACTORS");
            objs.g(330, &dict);
            for (r, _) in &d.reactors {
                objs.g(330, r);
            }
            objs.g(102, "}");
            objs.g(330, &dict);
            objs.g(100, "AcDbRasterImageDef");
            objs.g(90, 0);
            objs.g(1, &d.path);
            objs.f(10, d.size[0]);
            objs.f(20, d.size[1]);
            objs.f(11, 1.0);
            objs.f(21, 1.0);
            objs.g(280, 1);
            objs.g(281, 0);
            for (r, img) in &d.reactors {
                objs.g(0, "IMAGEDEF_REACTOR");
                objs.g(5, r);
                objs.g(330, img);
                objs.g(100, "AcDbRasterImageDefReactor");
                objs.g(90, 2);
                objs.g(330, img);
            }
        }
    }
    for kind in [crate::entities::drawing::underlay::Kind::Pdf, crate::entities::drawing::underlay::Kind::Dwf, crate::entities::drawing::underlay::Kind::Dgn] {
        let defs: Vec<&UnderlayDef> = w.underlays.iter().filter(|d| d.kind == kind).collect();
        if defs.is_empty() {
            continue;
        }
        class(&mut classes, kind.entity(), kind.reference_class(), "ObjectDBX Classes", 4095, true);
        class(&mut classes, kind.definition(), kind.definition_class(), "ObjectDBX Classes", 1153, false);
        let dict = format!("{:X}", w.next);
        w.next += 1;
        root.g(3, kind.dictionary());
        root.g(350, &dict);
        objs.g(0, "DICTIONARY");
        objs.g(5, &dict);
        objs.g(330, "A");
        objs.g(100, "AcDbDictionary");
        objs.g(281, 1);
        let mut used = std::collections::HashSet::new();
        for d in &defs {
            let stem = std::path::Path::new(&d.path.replace('\\', "/")).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| kind.label().into());
            let mut name = format!("{stem} - {}", d.page);
            let mut k = 1;
            while !used.insert(name.to_uppercase()) {
                k += 1;
                name = format!("{stem} - {} ({k})", d.page);
            }
            objs.g(3, name);
            objs.g(350, &d.handle);
        }
        for d in &defs {
            objs.g(0, kind.definition());
            objs.g(5, &d.handle);
            objs.g(102, "{ACAD_REACTORS");
            objs.g(330, &dict);
            for u in &d.users {
                objs.g(330, u);
            }
            objs.g(102, "}");
            objs.g(330, &dict);
            objs.g(100, "AcDbUnderlayDefinition");
            objs.g(1, &d.path);
            objs.g(2, &d.page);
        }
    }
    if w.wipeouts {
        class(&mut classes, "WIPEOUT", "AcDbWipeout", "WipeOut|AutoCAD Express Tool|expresstools@autodesk.com", 127, true);
        class(&mut classes, "WIPEOUTVARIABLES", "AcDbWipeoutVariables", "WipeOut|AutoCAD Express Tool|expresstools@autodesk.com", 0, false);
        let vars = w.handle();
        root.g(3, "ACAD_WIPEOUT_VARS");
        root.g(350, &vars);
        objs.g(0, "WIPEOUTVARIABLES");
        objs.g(5, &vars);
        objs.g(330, "A");
        objs.g(100, "AcDbWipeoutVariables");
        objs.g(70, if doc.wipeout_frame { 1 } else { 0 });
    }
    (classes.0, root.0, objs.0)
}

fn entity(o: &mut Out, w: &mut W, blocks: &mut Blocks, doc: &Document, e: &Entity, owner: &str) {
    let layer = layer_name(doc, e);
    let layer = layer.as_str();
    let c = e.color;
    w.lt = crate::entities::drawing::api::dxf_write::entity_linetype(doc, &e.linetype).map(str::to_string);
    w.ltscale = e.ltscale;
    let ms = owner;
    match &e.geom {
        Geom::Insert(ins) => insert(o, w, blocks, ms, layer, c, ins),
        Geom::Point(p) => {
            head(o, w, "POINT", ms, layer, c);
            o.g(100, "AcDbPoint");
            o.p(10, *p);
        }
        Geom::Line(a, b) => {
            head(o, w, "LINE", ms, layer, c);
            o.g(100, "AcDbLine");
            o.p(10, *a);
            o.p(11, *b);
        }
        Geom::Image(img) if let Some(u) = &img.underlay => {
            let def = match w.underlays.iter().position(|d| d.kind == u.kind && d.path == u.path && d.page == u.page) {
                Some(k) => k,
                None => {
                    let handle = w.handle();
                    w.underlays.push(UnderlayDef { kind: u.kind, path: u.path.clone(), page: u.page.clone(), handle, users: Vec::new() });
                    w.underlays.len() - 1
                }
            };
            let h = head(o, w, u.kind.entity(), ms, layer, c);
            w.underlays[def].users.push(h);
            o.g(100, "AcDbUnderlayReference");
            o.g(340, &w.underlays[def].handle);
            // The page at scale 1 in millimetres, as the file says it is.
            let mm = [u.page_points[0] / 72.0 * 25.4, u.page_points[1] / 72.0 * 25.4];
            let (du, dv) = (img.u.normalize_or(DVec3::X), img.v.normalize_or(DVec3::Y));
            let normal = du.cross(dv).normalize_or(DVec3::Z);
            let (ax, ay) = ocs_axes(normal);
            o.p(10, img.pos);
            o.f(41, img.u.length() * img.size[0] / mm[0].max(1e-12));
            o.f(42, img.v.length() * img.size[1] / mm[1].max(1e-12));
            o.f(43, 1.0);
            o.f(50, du.dot(ay).atan2(du.dot(ax)).to_degrees());
            o.p(210, normal);
            o.g(280, if img.clip.is_some() { u.flags | 1 } else { u.flags & !1 });
            o.g(281, u.contrast);
            o.g(282, u.fade);
            if let Some(c) = &img.clip {
                o.g(91, c.len());
                for p in c {
                    o.f(11, (p.x + 0.5) / img.size[0] * mm[0]);
                    o.f(21, mm[1] - (p.y + 0.5) / img.size[1] * mm[1]);
                }
            }
        }
        Geom::Image(img) if let Some(ole) = &img.ole => {
            // Back as the OLE object it was, its frame where the picture
            // now lies (OLE frames are upright boxes).
            let (lo, hi) = img.outline().iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
            let z = img.pos.z;
            let corners = [DVec3::new(lo.x, hi.y, z), DVec3::new(hi.x, hi.y, z), DVec3::new(hi.x, lo.y, z), DVec3::new(lo.x, lo.y, z)];
            let data = ole.with_corners(corners);
            use std::fmt::Write as _;
            head(o, w, "OLE2FRAME", ms, layer, c);
            o.g(100, "AcDbOle2Frame");
            o.g(70, ole.version);
            o.g(3, &ole.class);
            o.p(10, corners[0]);
            o.p(11, corners[2]);
            o.g(71, ole.kind);
            o.g(72, ole.tilemode);
            o.g(90, data.len());
            for chunk in data.chunks(127) {
                let mut hex = String::with_capacity(chunk.len() * 2);
                for b in chunk {
                    let _ = write!(hex, "{b:02X}");
                }
                o.g(310, hex);
            }
            o.g(1, "OLE");
        }
        Geom::Image(img) => {
            let def = match w.images.iter().position(|d| d.path == img.path) {
                Some(k) => k,
                None => {
                    let handle = w.handle();
                    w.images.push(ImageDef { path: img.path.clone(), handle, size: img.size, reactors: Vec::new() });
                    w.images.len() - 1
                }
            };
            let reactor = w.handle();
            let h = head(o, w, "IMAGE", ms, layer, c);
            o.g(100, "AcDbRasterImage");
            raster_body(o, img.pos, img.u, img.v, img.size, &w.images[def].handle, &reactor, img.clip.as_deref());
            w.images[def].reactors.push((reactor, h));
        }
        Geom::Wipeout(pts) => {
            w.wipeouts = true;
            head(o, w, "WIPEOUT", ms, layer, c);
            o.g(100, "AcDbWipeout");
            // A one-pixel image over the bounding box; the polygon clips it.
            let (lo, hi) = pts.iter().fold((DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
            let (dx, dy) = ((hi.x - lo.x).max(1e-9), (hi.y - lo.y).max(1e-9));
            let clip: Vec<DVec2> = pts.iter().map(|p| DVec2::new((p.x - lo.x) / dx - 0.5, 0.5 - (p.y - lo.y) / dy)).collect();
            raster_body(o, DVec3::new(lo.x, lo.y, pts.first().map_or(0.0, |p| p.z)), DVec3::X * dx, DVec3::Y * dy, [1.0, 1.0], "0", "0", Some(&clip));
        }
        Geom::Viewport(v) => {
            // A clip outline goes first, as the polyline the viewport names.
            let clip = v.clip.as_ref().filter(|c| c.len() >= 3).map(|pts| {
                let h = head(o, w, "LWPOLYLINE", ms, layer, c);
                o.g(100, "AcDbPolyline");
                o.g(90, pts.len());
                o.g(70, 1);
                if v.center.z != 0.0 {
                    o.f(38, v.center.z);
                }
                for p in pts {
                    o.f(10, p.x);
                    o.f(20, p.y);
                }
                h
            });
            w.viewports += 1;
            head(o, w, "VIEWPORT", ms, layer, c);
            o.g(100, "AcDbViewport");
            o.p(10, v.center);
            o.f(40, v.width);
            o.f(41, v.height);
            o.g(68, if v.on { w.viewports + 1 } else { 0 });
            o.g(69, w.viewports + 1);
            o.f(12, v.view_center.x);
            o.f(22, v.view_center.y);
            for (code, val) in [(13, 0.0), (23, 0.0), (14, 10.0), (24, 10.0), (15, 10.0), (25, 10.0)] {
                o.f(code, val);
            }
            o.p(16, v.dir);
            o.p(17, v.target);
            for (code, val) in [(42, 50.0), (43, 0.0), (44, 0.0)] {
                o.f(code, val);
            }
            o.f(45, v.view_height);
            for (code, val) in [(50, 0.0), (51, v.twist.to_degrees())] {
                o.f(code, val);
            }
            o.g(72, 1000);
            for name in &v.frozen {
                if let Some(h) = w.layer_handles.get(&name.to_uppercase()) {
                    o.g(331, h);
                }
            }
            o.g(90, if clip.is_some() { 32864 | 0x10000 } else { 32864 });
            if let Some(h) = &clip {
                o.g(340, h);
            }
            o.g(1, "");
            o.g(281, 0);
            o.g(71, 1);
            o.g(74, 0);
        }
        Geom::XLine { base, dir, ray } => {
            let kind = if *ray { "RAY" } else { "XLINE" };
            head(o, w, kind, ms, layer, c);
            o.g(100, if *ray { "AcDbRay" } else { "AcDbXline" });
            o.p(10, *base);
            o.p(11, dir.normalize_or(DVec3::X));
        }
        Geom::Circle { center, radius, normal } => {
            head(o, w, "CIRCLE", ms, layer, c);
            o.g(100, "AcDbCircle");
            o.p(10, to_ocs(*center, *normal));
            o.f(40, *radius);
            o.normal(*normal);
        }
        Geom::Arc { center, radius, start, end, normal } => {
            head(o, w, "ARC", ms, layer, c);
            o.g(100, "AcDbCircle");
            o.p(10, to_ocs(*center, *normal));
            o.f(40, *radius);
            o.normal(*normal);
            o.g(100, "AcDbArc");
            o.f(50, start.to_degrees().rem_euclid(360.0));
            o.f(51, end.to_degrees().rem_euclid(360.0));
        }
        Geom::Polyline { verts, normal, closed } => {
            head(o, w, "LWPOLYLINE", ms, layer, c);
            o.g(100, "AcDbPolyline");
            o.g(90, verts.len());
            o.g(70, if *closed { 1 } else { 0 });
            let elev = verts.first().map(|v| v.pos.dot(*normal)).unwrap_or(0.0);
            if elev != 0.0 {
                o.f(38, elev);
            }
            for v in verts {
                let q = to_ocs(v.pos, *normal);
                o.f(10, q.x);
                o.f(20, q.y);
                if v.bulge != 0.0 {
                    o.f(42, v.bulge);
                }
            }
            o.normal(*normal);
        }
        Geom::Text(t) if t.mtext => mtext(o, w, ms, layer, c, t),
        Geom::Text(t) => {
            if t.text.contains('\n') {
                for (line, p) in crate::entities::drawing::text::export_lines(t) {
                    if !line.is_empty() {
                        single_text(o, w, ms, layer, c, t, &line, p, 0);
                    }
                }
            } else {
                single_text(o, w, ms, layer, c, t, &t.text, t.pos, t.valign);
            }
        }
        Geom::AttDef(a) => {
            let t = &a.text;
            head(o, w, "ATTDEF", ms, layer, c);
            let first = t.text.lines().next().unwrap_or("");
            text_body(o, t, first, t.pos, t.valign);
            o.g(100, "AcDbAttributeDefinition");
            o.g(3, &a.prompt);
            o.g(2, &a.tag);
            o.g(70, a.flags);
            if t.valign != 0 {
                o.g(74, t.valign);
            }
        }
        Geom::Ellipse(el) => {
            head(o, w, "ELLIPSE", ms, layer, c);
            o.g(100, "AcDbEllipse");
            o.p(10, el.center);
            o.p(11, el.major);
            o.normal(el.normal);
            o.f(40, el.ratio);
            o.f(41, el.start);
            o.f(42, el.end);
        }
        Geom::Spline(sp) => spline(o, w, ms, layer, c, sp),
        Geom::Hatch(h) => hatch(o, w, ms, layer, c, h),
        Geom::Tolerance(t) => {
            head(o, w, "TOLERANCE", ms, layer, c);
            o.g(100, "AcDbFcf");
            o.g(3, "Standard");
            o.p(10, t.pos);
            o.g(1, &t.text);
            if t.normal.normalize_or(DVec3::Z).distance(DVec3::Z) > 1e-12 {
                o.p(210, t.normal);
            }
            o.p(11, t.dir);
            // Its own text height, as a style override.
            o.g(1001, "ACAD");
            o.g(1000, "DSTYLE");
            o.g(1002, "{");
            for (var, v) in [(140, t.height), (147, t.height * 0.25)] {
                o.g(1070, var);
                o.f(1040, v);
            }
            o.g(1002, "}");
        }
        Geom::Dim(d) => dimension(o, w, blocks, ms, layer, c, d),
        Geom::Mesh(faces) if faces.len() == 1 => {
            let f = &faces[0];
            head(o, w, "3DFACE", ms, layer, c);
            o.g(100, "AcDbFace");
            for (k, p) in f.pts.iter().enumerate() {
                o.p(10 + k as i32, *p);
            }
            if f.hidden != 0 {
                o.g(70, f.hidden);
            }
        }
        Geom::Mesh(faces) => polyface(o, w, ms, layer, c, faces),
        Geom::Solid(s) => match solid_sat(s) {
            Some(lines) => {
                head(o, w, s.kind.dxf(), ms, layer, c);
                o.g(100, "AcDbModelerGeometry");
                o.g(70, 1);
                // Encrypted, a group of at most 255 characters each; longer
                // lines go on in group 3.
                for l in lines {
                    let enc: Vec<char> = crate::entities::drawing::api::acis::encrypt(&l).chars().collect();
                    let mut start = 0;
                    let mut code = 1;
                    loop {
                        let mut end = (start + 255).min(enc.len());
                        // Keep a "^ " pair together.
                        if end < enc.len() && end > start + 1 && enc[end - 1] == '^' {
                            end -= 1;
                        }
                        o.g(code, enc[start..end].iter().collect::<String>());
                        code = 3;
                        start = end;
                        if start >= enc.len() {
                            break;
                        }
                    }
                }
            }
            // Open surfaces and the like: their faces.
            None => polyface(o, w, ms, layer, c, &crate::entities::drawing::solid::as_mesh_faces(s)),
        },
    }
}

/// The ACIS text to write for a solid: as read (moved by a transform if
/// it has been), or made from its triangles.
fn solid_sat(s: &crate::entities::drawing::model::Solid) -> Option<Vec<String>> {
    if let Some(sat) = &s.sat
        && crate::entities::drawing::api::acis::sat_version(&sat[0]).is_some_and(|v| v < 700)
    {
        if s.moved == glam::DMat4::IDENTITY {
            return Some((**sat).clone());
        }
        if let Some(moved) = crate::entities::drawing::api::acis::with_transform(sat, s.moved) {
            return Some(moved);
        }
    }
    let (pos, tris) = crate::entities::drawing::solid::closed_mesh(&Geom::Solid(Box::new(s.clone())))?;
    crate::entities::drawing::api::acis::write_sat(&pos, &tris)
}

pub fn write(doc: &Document) -> Vec<u8> {
    // Dynamic blocks' states, frozen into blocks of their own.
    let baked = crate::entities::drawing::block::bake_states(doc);
    let doc = baked.as_ref().unwrap_or(doc);
    let mut w = W { next: FIRST_HANDLE, lt: None, ltscale: 1.0, images: Vec::new(), wipeouts: false, underlays: Vec::new(), viewports: 0, layer_handles: std::collections::HashMap::new(), paper: false };

    // Layers; layer 0 must exist.
    let mut layers = Out(String::new());
    let mut n_layers = doc.layers.len();
    if !doc.layers.iter().any(|l| l.name == "0") {
        n_layers += 1;
        record(&mut layers, &mut w, "LAYER", LAYER_TABLE, "AcDbLayerTableRecord");
        layers.g(2, "0");
        layers.g(70, 0);
        layers.g(62, 7);
        layers.g(6, "Continuous");
        layers.g(370, -3);
        layers.g(390, PLOT_STYLE);
    }
    for l in &doc.layers {
        w.layer_handles.insert(l.name.to_uppercase(), format!("{:X}", w.next));
        record(&mut layers, &mut w, "LAYER", LAYER_TABLE, "AcDbLayerTableRecord");
        layers.g(2, &l.name);
        layers.g(70, 0);
        let c = l.color.to_aci() as i32;
        layers.g(62, if l.visible { c } else { -c });
        layers.g(6, crate::entities::drawing::api::dxf_write::layer_linetype(doc, l));
        layers.g(370, -3);
        layers.g(390, PLOT_STYLE);
    }

    let mut ltypes = Out(String::new());
    for lt in &doc.linetypes {
        record(&mut ltypes, &mut w, "LTYPE", LTYPE_TABLE, "AcDbLinetypeTableRecord");
        crate::entities::drawing::api::dxf_write::ltype_body(&mut ltypes, lt, true);
    }

    // Text styles; Standard always, with its template handle.
    let mut styles = Out(String::new());
    let has_standard = doc.styles.iter().any(|s| s.name.eq_ignore_ascii_case("Standard"));
    let std_default = crate::entities::drawing::model::TextStyle::default();
    let mut list: Vec<&crate::entities::drawing::model::TextStyle> = doc.styles.iter().collect();
    if !has_standard {
        list.insert(0, &std_default);
    }
    for st in &list {
        let h = if st.name.eq_ignore_ascii_case("Standard") { STANDARD_STYLE.to_string() } else { w.handle() };
        styles.g(0, "STYLE");
        styles.g(5, h);
        styles.g(330, STYLE_TABLE);
        styles.g(100, "AcDbSymbolTableRecord");
        styles.g(100, "AcDbTextStyleTableRecord");
        styles.g(2, &st.name);
        styles.g(70, 0);
        styles.f(40, st.height);
        styles.f(41, st.width);
        styles.f(50, st.oblique.to_degrees());
        styles.g(71, 0);
        styles.f(42, doc.text_height);
        styles.g(3, &st.font);
        styles.g(4, &st.bigfont);
    }

    let mut appids = Out(String::new());
    record(&mut appids, &mut w, "APPID", APPID_TABLE, "AcDbRegAppTableRecord");
    appids.g(2, APP);
    appids.g(70, 0);

    // Dimension style sized for this drawing, close to how we draw.
    let h = doc.suggested_text_height();
    let mut dimstyle = Out(String::new());
    dimstyle.g(0, "DIMSTYLE");
    dimstyle.g(105, STANDARD_DIMSTYLE);
    dimstyle.g(330, DIMSTYLE_TABLE);
    dimstyle.g(100, "AcDbSymbolTableRecord");
    dimstyle.g(100, "AcDbDimStyleTableRecord");
    dimstyle.g(2, "Standard");
    dimstyle.g(70, 0);
    for (code, v) in [(40, 1.0), (41, h), (42, h * 0.35), (44, h * 0.7), (140, h), (147, h * 0.1)] {
        dimstyle.f(code, v);
    }
    for (code, v) in [(73, 0), (74, 0), (77, 1), (78, 8), (271, 2), (272, 2)] {
        dimstyle.g(code, v);
    }
    dimstyle.g(340, STANDARD_STYLE);

    // The drawing's blocks: names first, so inserts can refer to them.
    let mut blocks = Blocks { list: Vec::new(), names: std::collections::HashMap::new(), dims: 0 };
    let defs = all_blocks(doc);
    let mut unnamed = 0;
    let mut records_of = Vec::new();
    for b in &defs {
        // Names starting with * are AutoCAD's own; ours get fresh ones.
        let name = if b.name.starts_with('*') || b.name.is_empty() {
            unnamed += 1;
            format!("*U{unnamed}")
        } else {
            b.name.clone()
        };
        blocks.names.insert(block_key(b), name);
        records_of.push(w.handle());
    }
    for (b, record) in defs.iter().zip(records_of) {
        let mut body = Out(String::new());
        for e in &b.ents {
            entity(&mut body, &mut w, &mut blocks, doc, e, &record);
        }
        let name = blocks.names[&block_key(b)].clone();
        blocks.list.push(AnonBlock { anonymous: name.starts_with('*'), name, record, body, base: b.base });
    }
    let mut ents = Out(String::new());
    for e in doc.model_entities() {
        entity(&mut ents, &mut w, &mut blocks, doc, e, MODEL_SPACE);
    }
    // Sheets: the first in the template's *Paper_Space (its entities in
    // ENTITIES), the others each in a *Paper_SpaceN block of their own.
    let mut order: Vec<usize> = (0..doc.layouts.len()).collect();
    order.sort_by_key(|&k| doc.layouts[k].order);
    let mut first_layout = "Layout1".to_string();
    let mut sheets: Vec<Sheet> = Vec::new();
    for (n, &k) in order.iter().enumerate() {
        let l = &doc.layouts[k];
        w.paper = true;
        if n == 0 {
            first_layout = l.name.clone();
            for e in doc.layout_entities(k) {
                entity(&mut ents, &mut w, &mut blocks, doc, e, PAPER_SPACE);
            }
        } else {
            let (record, handle) = (w.handle(), w.handle());
            let mut body = Out(String::new());
            for e in doc.layout_entities(k) {
                entity(&mut body, &mut w, &mut blocks, doc, e, &record);
            }
            sheets.push((l.name.clone(), n as i64 + 1, record, handle, body, l.limits));
        }
        w.paper = false;
    }
    let blocks = blocks.list;

    let mut records = Out(String::new());
    let mut block_sec = Out(String::new());
    let mut layout_dict = Out(String::new());
    let mut layout_objs = Out(String::new());
    for (k, (name, order, record, handle, body, limits)) in sheets.iter().enumerate() {
        let bname = format!("*Paper_Space{k}");
        records.g(0, "BLOCK_RECORD");
        records.g(5, record);
        records.g(330, BLOCK_TABLE);
        records.g(100, "AcDbSymbolTableRecord");
        records.g(100, "AcDbBlockTableRecord");
        records.g(2, &bname);
        records.g(340, handle);
        block_sec.g(0, "BLOCK");
        block_sec.g(5, w.handle());
        block_sec.g(330, record);
        block_sec.g(100, "AcDbEntity");
        block_sec.g(67, 1);
        block_sec.g(8, "0");
        block_sec.g(100, "AcDbBlockBegin");
        block_sec.g(2, &bname);
        block_sec.g(70, 0);
        block_sec.p(10, DVec3::ZERO);
        block_sec.g(3, &bname);
        block_sec.g(1, "");
        block_sec.0.push_str(&body.0);
        block_sec.g(0, "ENDBLK");
        block_sec.g(5, w.handle());
        block_sec.g(330, record);
        block_sec.g(100, "AcDbEntity");
        block_sec.g(67, 1);
        block_sec.g(8, "0");
        block_sec.g(100, "AcDbBlockEnd");
        layout_dict.g(3, name);
        layout_dict.g(350, handle);
        layout_object(&mut layout_objs, handle, name, *order, record, *limits);
    }
    for b in &blocks {
        records.g(0, "BLOCK_RECORD");
        records.g(5, &b.record);
        records.g(330, BLOCK_TABLE);
        records.g(100, "AcDbSymbolTableRecord");
        records.g(100, "AcDbBlockTableRecord");
        records.g(2, &b.name);
        records.g(340, 0);
        let bh = w.handle();
        block_sec.g(0, "BLOCK");
        block_sec.g(5, bh);
        block_sec.g(330, &b.record);
        block_sec.g(100, "AcDbEntity");
        block_sec.g(8, "0");
        block_sec.g(100, "AcDbBlockBegin");
        block_sec.g(2, &b.name);
        block_sec.g(70, if b.anonymous { 1 } else { 0 });
        block_sec.p(10, b.base);
        block_sec.g(3, &b.name);
        block_sec.g(1, "");
        block_sec.0.push_str(&b.body.0);
        let eh = w.handle();
        block_sec.g(0, "ENDBLK");
        block_sec.g(5, eh);
        block_sec.g(330, &b.record);
        block_sec.g(100, "AcDbEntity");
        block_sec.g(8, "0");
        block_sec.g(100, "AcDbBlockEnd");
    }

    let point = |p: DVec3| {
        let mut o = Out(String::new());
        o.p(10, p);
        o.0
    };
    let (lo, hi) = doc.bounds().unwrap_or((DVec3::ZERO, DVec3::ZERO));
    let one = |code: i32, v: &str| {
        let mut o = Out(String::new());
        o.g(code, v);
        o.0
    };
    let current = doc.layers.get(doc.current_layer).map(|l| l.name.as_str()).unwrap_or("0");
    let current_style = doc.current_text_style().name;
    let (classes, root_dict, objects) = raster_objects(&mut w, doc);
    let seed = format!("{:X}", w.next);
    let out = TEMPLATE
        .replace("{{CLASSES}}", &classes)
        .replace("{{ROOT_DICT}}", &root_dict)
        .replace("{{OBJECTS}}", &(objects + &layout_objs.0))
        .replace("{{LAYOUT1}}", &first_layout)
        .replace("{{LAYOUT_DICT}}", &layout_dict.0)
        .replace("{{EXTMIN}}", &point(lo))
        .replace("{{EXTMAX}}", &point(hi))
        .replace("{{TEXTSIZE}}", &{
            let mut o = Out(String::new());
            o.f(40, doc.text_height);
            o.0
        })
        .replace("{{TEXTSTYLE}}", &one(7, &current_style))
        .replace("{{CLAYER}}", &one(8, current))
        .replace("{{HANDSEED}}", &one(5, &seed))
        .replace("{{LTSCALE}}", &{
            let mut o = Out(String::new());
            o.f(40, doc.ltscale);
            o.0
        })
        .replace("{{N_LTYPE}}", &(3 + doc.linetypes.len()).to_string())
        .replace("{{T_LTYPE}}", &ltypes.0)
        .replace("{{N_LAYER}}", &n_layers.to_string())
        .replace("{{T_LAYER}}", &layers.0)
        .replace("{{N_STYLE}}", &list.len().to_string())
        .replace("{{T_STYLE}}", &styles.0)
        .replace("{{N_APPID}}", "3")
        .replace("{{T_APPID}}", &appids.0)
        .replace("{{N_DIMSTYLE}}", "1")
        .replace("{{T_DIMSTYLE}}", &dimstyle.0)
        .replace("{{N_BLOCK_RECORD}}", &(2 + blocks.len() + sheets.len()).to_string())
        .replace("{{T_BLOCK_RECORD}}", &records.0)
        .replace("{{BLOCKS}}", &block_sec.0)
        .replace("{{ENTITIES}}", &ents.0);
    debug_assert!(!out.contains("{{"), "template mark left unfilled");
    encode_cp949(&out)
}

/// A sheet after the first: name, tab order, block record and layout
/// handles, its entities, its limits.
type Sheet = (String, i64, String, String, Out, Option<(DVec2, DVec2)>);

/// A sheet's LAYOUT object, set up as the template's own (A3 landscape).
fn layout_object(o: &mut Out, handle: &str, name: &str, order: i64, record: &str, limits: Option<(DVec2, DVec2)>) {
    let (lo, hi) = limits.unwrap_or((DVec2::ZERO, DVec2::new(420.0, 297.0)));
    o.g(0, "LAYOUT");
    o.g(5, handle);
    o.g(330, "D");
    o.g(100, "AcDbPlotSettings");
    o.g(1, "");
    o.g(4, "A3");
    o.g(6, "");
    for (code, v) in [(40, 7.5), (41, 20.0), (42, 7.5), (43, 20.0), (44, 420.0), (45, 297.0), (46, 0.0), (47, 0.0), (48, 0.0), (49, 0.0), (140, 0.0), (141, 0.0), (142, 1.0), (143, 1.0)] {
        o.f(code, v);
    }
    for (code, v) in [(70, 0), (72, 1), (73, 0), (74, 5)] {
        o.g(code, v);
    }
    o.g(7, "");
    for (code, v) in [(75, 16), (76, 0), (77, 2), (78, 300)] {
        o.g(code, v);
    }
    for (code, v) in [(147, 1.0), (148, 0.0), (149, 0.0)] {
        o.f(code, v);
    }
    o.g(100, "AcDbLayout");
    o.g(1, name);
    o.g(70, 1);
    o.g(71, order);
    o.f(10, lo.x);
    o.f(20, lo.y);
    o.f(11, hi.x);
    o.f(21, hi.y);
    for (code, v) in [(12, 0.0), (22, 0.0), (32, 0.0), (14, 1e20), (24, 1e20), (34, 1e20), (15, -1e20), (25, -1e20), (35, -1e20), (146, 0.0), (13, 0.0), (23, 0.0), (33, 0.0), (16, 1.0), (26, 0.0), (36, 0.0), (17, 0.0), (27, 1.0), (37, 0.0)] {
        o.f(code, v);
    }
    o.g(76, 1);
    o.g(330, record);
}

/// Start of a symbol table record.
fn record(o: &mut Out, w: &mut W, kind: &str, table: &str, class: &str) {
    o.g(0, kind);
    o.g(5, w.handle());
    o.g(330, table);
    o.g(100, "AcDbSymbolTableRecord");
    o.g(100, class);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::drawing::model::{Color, Dim, Ellipse, MeshFace, PolyVertex};
    use crate::entities::drawing::geom;

    fn ent(layer: usize, geom: Geom) -> Entity {
        Entity::new(layer, EntColor::ByLayer, geom)
    }

    fn same_shape(a: &Geom, b: &Geom) {
        let (sa, sb) = (geom::strips(a), geom::strips(b));
        assert_eq!(sa.len(), sb.len(), "{}", a.kind_name());
        for (x, y) in sa.iter().zip(&sb) {
            assert_eq!(x.len(), y.len(), "{}", a.kind_name());
            for (p, q) in x.iter().zip(y) {
                assert!(p.distance(*q) < 1e-6, "{} {p} vs {q}", a.kind_name());
            }
        }
    }

    #[test]
    fn keeps_sheets_and_their_viewports() {
        let mut doc = Document::default();
        let hidden = doc.layer_index("치수");
        doc.entities.push(ent(0, Geom::Line(DVec3::ZERO, DVec3::new(100.0, 0.0, 0.0))));
        doc.entities.push(ent(hidden, Geom::Circle { center: DVec3::new(50.0, 0.0, 0.0), radius: 5.0, normal: DVec3::Z }));
        let vp = |frozen: Vec<String>| crate::entities::drawing::model::Viewport {
            center: DVec3::new(150.0, 100.0, 0.0),
            width: 200.0,
            height: 100.0,
            target: DVec3::ZERO,
            dir: DVec3::Z,
            view_center: glam::DVec2::new(50.0, 0.0),
            view_height: 50.0,
            twist: 0.0,
            on: true,
            frozen,
            clip: None,
        };
        let sheet = |name: &str, order, frozen| crate::entities::drawing::model::Layout {
            name: name.into(),
            order,
            entities: vec![ent(0, Geom::Line(DVec3::ZERO, DVec3::new(420.0, 0.0, 0.0))), ent(0, Geom::Viewport(Box::new(vp(frozen))))],
            limits: None,
        };
        doc.layouts = vec![sheet("평면도", 1, vec![]), sheet("단면도", 2, vec!["치수".into()])];
        // The second sheet's window is a triangle.
        let tri = vec![glam::DVec2::new(50.0, 50.0), glam::DVec2::new(250.0, 50.0), glam::DVec2::new(150.0, 150.0)];
        if let Geom::Viewport(v) = &mut doc.layouts[1].entities[1].geom {
            v.clip = Some(tri.clone());
        }
        // Saved while a sheet is shown: the model still goes to model space.
        doc.set_space(Some(1));
        let (mut back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        assert_eq!(back.entities.len(), 2, "model only");
        let names: Vec<&str> = back.layouts.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["평면도", "단면도"]);
        for (k, l) in back.layouts.iter().enumerate() {
            assert_eq!(l.entities.len(), 2, "{}", l.name);
            let Geom::Viewport(v) = &l.entities[1].geom else { panic!("{:?}", l.entities[1].geom) };
            assert!((v.view_height - 50.0).abs() < 1e-9 && v.view_center.x == 50.0);
            assert_eq!(v.frozen, if k == 0 { vec![] } else { vec!["치수".to_string()] });
            assert_eq!(v.clip, if k == 0 { None } else { Some(tri.clone()) }, "the outline is the viewport's, not an entity of its own");
            // The model's (50, 0) lands on the window's centre, at scale 2.
            let p = v.model_to_sheet().transform_point3(DVec3::new(60.0, 0.0, 0.0));
            assert!((p.x - 170.0).abs() < 1e-9 && (p.y - 100.0).abs() < 1e-9, "{p}");
        }
        back.set_space(Some(0));
        assert_eq!(back.entities.len(), 2);
        assert_eq!(back.model_entities().len(), 2);
        back.set_space(None);
        assert!(matches!(back.entities[0].geom, Geom::Line(..)) && back.layouts[0].entities.len() == 2);
    }

    #[test]
    fn keeps_every_kind() {
        let mut doc = Document::default();
        let wall = doc.layer_index("벽체");
        doc.layers[wall].color = Color::Aci(1);
        let st = doc.current_text_style();
        doc.entities.push(ent(wall, Geom::Line(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0))));
        doc.entities.push(ent(0, Geom::Arc { center: DVec3::new(1.0, 2.0, 3.0), radius: 4.0, start: 0.5, end: 2.0, normal: DVec3::new(0.0, -1.0, 0.0) }));
        doc.entities.push(ent(
            0,
            Geom::Polyline {
                verts: vec![PolyVertex { pos: DVec3::new(0.0, 0.0, 2.0), bulge: 1.0 }, PolyVertex { pos: DVec3::new(2.0, 0.0, 2.0), bulge: 0.0 }],
                normal: DVec3::Z,
                closed: false,
            },
        ));
        doc.entities.push(ent(0, Geom::Ellipse(Box::new(Ellipse { center: DVec3::new(5.0, 5.0, 0.0), major: DVec3::new(3.0, 1.0, 0.0), ratio: 0.4, start: 0.3, end: 4.0, normal: DVec3::Z }))));
        let mut t = crate::entities::drawing::model::Text::new("주의사항\n⌀300 {괄호} \\끝".into(), DVec3::new(1.0, 9.0, 0.0), 2.5, &st);
        t.mtext = true;
        t.wrap = 40.0;
        t.rotation = 0.25;
        t.valign = 3;
        doc.entities.push(ent(wall, Geom::Text(Box::new(t))));
        let mut h = crate::entities::drawing::hatch::new_hatch(vec![vec![DVec3::ZERO, DVec3::new(20.0, 0.0, 0.0), DVec3::new(20.0, 10.0, 0.0), DVec3::new(0.0, 10.0, 0.0)]], DVec3::Z, "ANSI37", 2.0, 0.3);
        h.origin = DVec3::ZERO;
        doc.entities.push(ent(0, Geom::Hatch(Box::new(h))));
        doc.entities.push(ent(
            0,
            Geom::Dim(Box::new(Dim {
                kind: DimKind::Linear,
                a: DVec3::ZERO,
                b: DVec3::new(30.0, 5.0, 0.0),
                c: DVec3::ZERO,
                at: DVec3::new(15.0, -8.0, 0.0),
                angle: 0.0,
                normal: DVec3::Z,
                text: "<> 완성".into(),
                height: 2.5,
                style: st.name.clone(),
                font: st.font.clone(),
                bigfont: st.bigfont.clone(),
            })),
        ));
        let cube = geom::make_box(DVec3::ZERO, DVec3::new(1.0, 1.0, 0.0), DVec3::Z, 1.0);
        doc.entities.push(ent(0, cube));
        doc.entities.push(ent(0, Geom::Mesh(vec![MeshFace { pts: [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Y], hidden: 2 }])));

        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        assert_eq!(back.entities.len(), doc.entities.len());
        assert_eq!(back.layers[back.entities[0].layer].name, "벽체");
        for (a, b) in doc.entities.iter().zip(&back.entities) {
            assert_eq!(a.geom.kind_name(), b.geom.kind_name());
            match (&a.geom, &b.geom) {
                (Geom::Text(x), Geom::Text(y)) => {
                    assert_eq!(x.text, y.text);
                    assert!((x.rotation - y.rotation).abs() < 1e-9);
                    assert_eq!((x.halign, x.valign, x.wrap), (y.halign, y.valign, y.wrap));
                }
                (Geom::Hatch(x), Geom::Hatch(y)) => {
                    assert_eq!(x.pattern, y.pattern);
                    assert!((x.scale - y.scale).abs() < 1e-9 && (x.angle - y.angle).abs() < 1e-9);
                    // Same lines drawn.
                    let (lx, ly) = (crate::entities::drawing::hatch::layout(x), crate::entities::drawing::hatch::layout(y));
                    assert_eq!(lx.strokes.len(), ly.strokes.len());
                }
                (Geom::Dim(x), Geom::Dim(y)) => {
                    assert_eq!(x.text, y.text);
                    assert_eq!(x.height, y.height);
                    same_shape(&a.geom, &b.geom);
                }
                _ => same_shape(&a.geom, &b.geom),
            }
        }
    }

    #[test]
    fn spline_round_trip() {
        let mut doc = Document::default();
        let ctrl = vec![DVec3::ZERO, DVec3::new(1.0, 2.0, 0.0), DVec3::new(3.0, -1.0, 0.0), DVec3::new(4.0, 1.0, 0.0)];
        let sp = Spline { degree: 3, knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0], ctrl, weights: Vec::new(), fit: Vec::new(), closed: false };
        doc.entities.push(ent(0, Geom::Spline(Box::new(sp))));
        let fit = Spline { degree: 3, knots: Vec::new(), ctrl: Vec::new(), weights: Vec::new(), fit: vec![DVec3::ZERO, DVec3::X, DVec3::new(2.0, 1.0, 0.0)], closed: false };
        doc.entities.push(ent(0, Geom::Spline(Box::new(fit))));
        let (back, _) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        same_shape(&doc.entities[0].geom, &back.entities[0].geom);
        // Fit points only: written as the curve we draw through them.
        same_shape(&doc.entities[1].geom, &back.entities[1].geom);
        // That curve passes through every fit point and is smooth there.
        let pts = geom::strips(&doc.entities[1].geom).remove(0);
        let off_curve = |f: DVec3| {
            pts.windows(2)
                .map(|w| {
                    let (a, b) = (w[0], w[1]);
                    let t = ((f - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
                    f.distance(a + (b - a) * t)
                })
                .fold(f64::INFINITY, f64::min)
        };
        for f in [DVec3::ZERO, DVec3::X, DVec3::new(2.0, 1.0, 0.0)] {
            assert!(off_curve(f) < 1e-3, "{f}: {}", off_curve(f));
        }
        assert!(pts.len() > 10);
    }

    #[test]
    fn keeps_angular_and_radial_dimensions() {
        let mut doc = Document::default();
        let st = doc.current_text_style();
        let base = Dim {
            kind: DimKind::Angular,
            a: DVec3::new(10.0, 0.0, 0.0),
            b: DVec3::new(0.0, 10.0, 0.0),
            c: DVec3::new(1.0, 1.0, 0.0),
            at: DVec3::new(6.0, 6.0, 0.0),
            angle: 0.0,
            normal: DVec3::Z,
            text: String::new(),
            height: 2.5,
            style: st.name.clone(),
            font: st.font.clone(),
            bigfont: st.bigfont.clone(),
        };
        for kind in [DimKind::Angular, DimKind::Radius, DimKind::Diameter] {
            doc.entities.push(ent(0, Geom::Dim(Box::new(Dim { kind, ..base.clone() }))));
        }
        let (back, _) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        for (a, b) in doc.entities.iter().zip(&back.entities) {
            let (Geom::Dim(x), Geom::Dim(y)) = (&a.geom, &b.geom) else { panic!("{}", b.geom.kind_name()) };
            assert_eq!(x, y);
        }
        // R12 keeps the picture.
        let (old, _) = crate::entities::drawing::api::dxf::load(&crate::entities::drawing::api::dxf_write::write_r12(&doc)).unwrap();
        assert!(!old.entities.is_empty());
    }

    #[test]
    fn keeps_construction_lines() {
        let mut doc = Document::default();
        let d = DVec3::new(1.0, 1.0, 0.0).normalize();
        doc.entities.push(ent(0, Geom::XLine { base: DVec3::new(5.0, 6.0, 0.0), dir: d, ray: false }));
        doc.entities.push(ent(0, Geom::XLine { base: DVec3::ZERO, dir: DVec3::Y, ray: true }));
        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty());
        let Geom::XLine { base, dir, ray: false } = back.entities[0].geom else { panic!() };
        assert!(base.distance(DVec3::new(5.0, 6.0, 0.0)) < 1e-9 && dir.distance(d) < 1e-9);
        assert!(matches!(back.entities[1].geom, Geom::XLine { ray: true, .. }));
        // R12 gets long lines in their place.
        let (old, _) = crate::entities::drawing::api::dxf::load(&crate::entities::drawing::api::dxf_write::write_r12(&doc)).unwrap();
        assert!(old.entities.iter().all(|e| matches!(e.geom, Geom::Line(..))));
    }

    #[test]
    fn keeps_linetypes() {
        let mut doc = Document::default();
        doc.ltscale = 50.0;
        doc.ensure_linetype("CENTER");
        doc.ensure_linetype("HIDDEN");
        let axis = doc.layer_index("중심선");
        doc.layers[axis].linetype = "CENTER".into();
        doc.entities.push(ent(axis, Geom::Line(DVec3::ZERO, DVec3::new(100.0, 0.0, 0.0))));
        let mut hidden = ent(0, Geom::Circle { center: DVec3::ZERO, radius: 5.0, normal: DVec3::Z });
        hidden.linetype = "HIDDEN".into();
        hidden.ltscale = 0.5;
        doc.entities.push(hidden);
        // A name the drawing does not define is written as BYLAYER.
        let mut stray = ent(0, Geom::Point(DVec3::ZERO));
        stray.linetype = "NOSUCH".into();
        doc.entities.push(stray);

        // R12 has no per-entity linetype scale.
        for (bytes, r2000) in [(write(&doc), true), (crate::entities::drawing::api::dxf_write::write_r12(&doc), false)] {
            let (back, _) = crate::entities::drawing::api::dxf::load(&bytes).unwrap();
            assert_eq!(back.ltscale, 50.0);
            assert_eq!(back.linetype("CENTER").unwrap().dashes, doc.linetype("CENTER").unwrap().dashes);
            let l = back.layers.iter().find(|l| l.name == "중심선").unwrap();
            assert_eq!(l.linetype, "CENTER");
            assert_eq!(back.entities[1].linetype, "HIDDEN");
            assert_eq!(back.entities[1].ltscale, if r2000 { 0.5 } else { 1.0 });
            assert_eq!(back.entities[2].linetype, "");
            assert!(back.pattern("", back.entities[0].layer).is_some());
        }
    }

    #[test]
    fn keeps_tolerance_frames() {
        let mut doc = Document::default();
        let code = "{\\Fgdt;j}%%v{\\Fgdt;n}0.05{\\Fgdt;m}%%v%%vA%%vB%%v^J{\\Fgdt;r}%%v0.1";
        let dir = DVec3::new(0.0, 1.0, 0.0);
        doc.entities.push(ent(0, Geom::Tolerance(Box::new(crate::entities::drawing::model::Tolerance { text: code.into(), pos: DVec3::new(10.0, 20.0, 0.0), dir, normal: DVec3::Z, height: 3.5 }))));
        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        let Geom::Tolerance(t) = &back.entities[0].geom else { panic!("{}", back.entities[0].geom.kind_name()) };
        assert_eq!(t.text, code);
        assert_eq!(t.height, 3.5);
        assert!(t.pos.distance(DVec3::new(10.0, 20.0, 0.0)) < 1e-12 && t.dir.distance(dir) < 1e-12);
        // R12: a block of lines and text in its place.
        let (old, _) = crate::entities::drawing::api::dxf::load(&crate::entities::drawing::api::dxf_write::write_r12(&doc)).unwrap();
        let Geom::Insert(i) = &old.entities[0].geom else { panic!() };
        let texts: Vec<String> = crate::entities::drawing::block::leaves(i).into_iter().filter_map(|l| if let Geom::Text(t) = l.geom { Some(t.text) } else { None }).collect();
        assert_eq!(texts, ["0.05", "A", "B", "0.1"]);
    }

    #[test]
    fn keeps_images_and_wipeouts() {
        let mut doc = Document::default();
        let img = |pos: DVec3, clip: Option<Vec<DVec2>>| crate::entities::drawing::model::Image { path: r"C:\도면\사진 1.png".into(), pos, u: DVec3::new(0.5, 0.0, 0.0), v: DVec3::new(0.0, 0.5, 0.0), size: [200.0, 100.0], clip, ole: None, underlay: None };
        doc.entities.push(ent(0, Geom::Line(DVec3::ZERO, DVec3::new(100.0, 0.0, 0.0))));
        doc.entities.push(ent(0, Geom::Wipeout(vec![DVec3::new(10.0, 10.0, 0.0), DVec3::new(60.0, 10.0, 0.0), DVec3::new(35.0, 70.0, 0.0)])));
        doc.entities.push(ent(0, Geom::Image(Box::new(img(DVec3::new(120.0, 0.0, 0.0), None)))));
        let tri = vec![DVec2::new(20.0, 10.0), DVec2::new(180.0, 10.0), DVec2::new(100.0, 95.0)];
        doc.entities.push(ent(0, Geom::Image(Box::new(img(DVec3::new(0.0, 80.0, 0.0), Some(tri.clone()))))));
        // One in a block, so its definition is shared from the blocks section.
        let block = std::sync::Arc::new(crate::entities::drawing::model::Block::new("사진틀", DVec3::ZERO, vec![ent(0, Geom::Image(Box::new(img(DVec3::ZERO, None))))]));
        doc.blocks.push(block.clone());
        doc.entities.push(ent(0, Geom::Insert(Box::new(crate::entities::drawing::model::Insert::new(block, DVec3::new(300.0, 0.0, 0.0))))));
        doc.wipeout_frame = false;

        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        assert!(!back.wipeout_frame && back.image_frame);
        let Geom::Wipeout(w) = &back.entities[1].geom else { panic!("{}", back.entities[1].geom.kind_name()) };
        assert_eq!(w.len(), 3);
        for (a, b) in w.iter().zip([DVec3::new(10.0, 10.0, 0.0), DVec3::new(60.0, 10.0, 0.0), DVec3::new(35.0, 70.0, 0.0)]) {
            assert!(a.distance(b) < 1e-9, "{a} {b}");
        }
        let Geom::Image(a) = &back.entities[2].geom else { panic!() };
        assert_eq!(a.path, r"C:\도면\사진 1.png");
        assert_eq!(a.size, [200.0, 100.0]);
        assert!(a.clip.is_none());
        let o = a.outline();
        assert!(o[0].distance(DVec3::new(120.0, 50.0, 0.0)) < 1e-9 && o[2].distance(DVec3::new(220.0, 0.0, 0.0)) < 1e-9, "{o:?}");
        let Geom::Image(b) = &back.entities[3].geom else { panic!() };
        assert_eq!(b.clip.as_deref().map(|c| c.len()), Some(4), "closed polygon, first point repeated");
        assert_eq!(b.clip_pixels(), tri);
        let Geom::Insert(i) = &back.entities[4].geom else { panic!() };
        assert!(matches!(i.block.ents[0].geom, Geom::Image(_)));
        // R12 has neither: outlines only.
        let (old, _) = crate::entities::drawing::api::dxf::load(&crate::entities::drawing::api::dxf_write::write_r12(&doc)).unwrap();
        assert!(old.entities.iter().all(|e| !matches!(e.geom, Geom::Image(_) | Geom::Wipeout(_))));
    }

    #[test]
    fn keeps_attribute_definitions() {
        let mut doc = Document::default();
        let st = doc.current_text_style();
        let def = |tag: &str, prompt: &str, value: &str, y: f64, flags: u8| {
            let mut text = crate::entities::drawing::model::Text::new(value.into(), DVec3::new(1.0, y, 0.0), 2.5, &st);
            text.halign = 1;
            text.valign = 2;
            ent(0, Geom::AttDef(Box::new(crate::entities::drawing::model::AttDef { tag: tag.into(), prompt: prompt.into(), text, flags })))
        };
        let ents = vec![
            ent(0, Geom::Line(DVec3::ZERO, DVec3::new(50.0, 0.0, 0.0))),
            def("도면명", "도면 이름을 입력", "무제", 2.0, 0),
            def("작성자", "", "", 6.0, crate::entities::drawing::model::ATT_INVISIBLE),
            def("회사", "", "뚝딱", 10.0, crate::entities::drawing::model::ATT_CONSTANT),
        ];
        let block = std::sync::Arc::new(crate::entities::drawing::model::Block::new("표제", DVec3::ZERO, ents));
        doc.blocks.push(block.clone());
        let mut ins = crate::entities::drawing::model::Insert::new(block, DVec3::new(100.0, 0.0, 0.0));
        crate::entities::drawing::block::sync_attribs(&mut ins);
        ins.attribs[0].text.text = "배치도".into();
        doc.entities.push(ent(0, Geom::Insert(Box::new(ins))));

        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty());
        let Geom::Insert(b) = &back.entities[0].geom else { panic!() };
        let defs: Vec<&crate::entities::drawing::model::AttDef> = b.block.ents.iter().filter_map(|e| if let Geom::AttDef(a) = &e.geom { Some(&**a) } else { None }).collect();
        assert_eq!(defs.len(), 3);
        assert_eq!((defs[0].tag.as_str(), defs[0].prompt.as_str(), defs[0].text.text.as_str()), ("도면명", "도면 이름을 입력", "무제"));
        assert_eq!((defs[0].text.halign, defs[0].text.valign), (1, 2));
        assert_eq!(defs[1].flags, crate::entities::drawing::model::ATT_INVISIBLE);
        assert!(defs[2].constant());
        // Values: the typed one, and the hidden one kept but not drawn.
        assert_eq!(b.attribs.len(), 2);
        assert_eq!(b.attribs[0].text.text, "배치도");
        assert!(b.attribs[1].invisible);
        let shown: Vec<String> = crate::entities::drawing::block::leaves(b).into_iter().filter_map(|l| if let Geom::Text(t) = l.geom { Some(t.text) } else { None }).collect();
        assert_eq!(shown, ["뚝딱", "배치도"]);
        // R12: opened up, so only what shows.
        let (old, _) = crate::entities::drawing::api::dxf::load(&crate::entities::drawing::api::dxf_write::write_r12(&doc)).unwrap();
        let texts: Vec<String> = old.entities.iter().filter_map(|e| if let Geom::Text(t) = &e.geom { Some(t.text.clone()) } else { None }).collect();
        assert_eq!(texts, ["뚝딱", "배치도"]);
    }

    #[test]
    fn keeps_blocks_and_attributes() {
        use crate::entities::drawing::model::{Attrib, Block, Insert};
        use std::sync::Arc;
        let mut doc = Document::default();
        let wall = doc.layer_index("벽체");
        let st = doc.current_text_style();
        let door = Arc::new(Block {
            name: "문900".into(),
            base: DVec3::new(1.0, 1.0, 0.0),
            ents: vec![
                ent(0, Geom::Line(DVec3::new(1.0, 1.0, 0.0), DVec3::new(10.0, 1.0, 0.0))),
                Entity::new(wall, EntColor::Color(Color::Aci(3)), Geom::Arc { center: DVec3::new(1.0, 1.0, 0.0), radius: 9.0, start: 0.0, end: 1.5, normal: DVec3::Z }),
            ],
            vis: None,
            source: None,
        });
        // A block holding another block, and one nobody inserts.
        let pair = Arc::new(Block::new("문쌍", DVec3::ZERO, vec![ent(wall, Geom::Insert(Box::new(Insert::new(door.clone(), DVec3::new(20.0, 0.0, 0.0)))))]));
        let spare = Arc::new(Block::new("*U7", DVec3::ZERO, vec![ent(0, Geom::Point(DVec3::X))]));
        doc.blocks = vec![door.clone(), pair.clone(), spare];
        let mut ins = Insert::new(door.clone(), DVec3::new(50.0, 5.0, 0.0));
        ins.scale = DVec3::new(-2.0, 2.0, 1.0);
        ins.rotation = 0.5;
        ins.attribs.push(Attrib { tag: "번호".into(), text: crate::entities::drawing::model::Text::new("D-01".into(), DVec3::new(52.0, 3.0, 0.0), 2.5, &st), invisible: false });
        doc.entities.push(Entity::new(wall, EntColor::Color(Color::Aci(1)), Geom::Insert(Box::new(ins))));
        doc.entities.push(ent(0, Geom::Insert(Box::new(Insert::new(pair, DVec3::ZERO)))));

        let (back, report) = crate::entities::drawing::api::dxf::load(&write(&doc)).unwrap();
        assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
        assert_eq!(back.entities.len(), 2);
        // Unused anonymous blocks are AutoCAD's leftovers: not read back.
        assert_eq!(back.blocks.len(), 2, "{:?}", back.blocks.iter().map(|b| &b.name).collect::<Vec<_>>());
        for (a, b) in doc.entities.iter().zip(&back.entities) {
            let (Geom::Insert(x), Geom::Insert(y)) = (&a.geom, &b.geom) else { panic!() };
            assert_eq!(x.block.name, y.block.name);
            assert_eq!(x.attribs.len(), y.attribs.len());
            for (p, q) in x.attribs.iter().zip(&y.attribs) {
                assert_eq!((&p.tag, &p.text.text), (&q.tag, &q.text.text));
            }
            same_shape(&a.geom, &b.geom);
            // Pieces keep their own layers and colours.
            let (lx, ly) = (crate::entities::drawing::block::leaves(x), crate::entities::drawing::block::leaves(y));
            for (p, q) in lx.iter().zip(&ly) {
                assert_eq!((p.layer.map(|l| &doc.layers[l].name), p.color), (q.layer.map(|l| &back.layers[l].name), q.color));
            }
        }
        // The nested insert shares the definition the top-level one uses.
        let (Geom::Insert(top), Geom::Insert(pair)) = (&back.entities[0].geom, &back.entities[1].geom) else { panic!() };
        let Geom::Insert(inner) = &pair.block.ents[0].geom else { panic!() };
        assert!(Arc::ptr_eq(&top.block, &inner.block));
    }
}
