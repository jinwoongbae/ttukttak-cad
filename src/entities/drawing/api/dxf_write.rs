//! DXF writer, R12 (AC1009) ASCII in code page 949: the old, plainest
//! DXF, for programs that read nothing newer. Hatches and dimensions go in
//! as anonymous blocks, ellipses and splines as polylines. The normal save
//! is R2000 (`dxf_r2000`), which keeps them.

use crate::entities::drawing::model::{Document, EntColor, Geom, ocs_axes};
use glam::DVec3;
use std::fmt::Write;

pub(crate) struct Out(pub String);

impl Out {
    pub fn g(&mut self, code: i32, v: impl std::fmt::Display) {
        let _ = write!(self.0, "{code:>3}\r\n{v}\r\n");
    }
    pub fn f(&mut self, code: i32, v: f64) {
        // Avoid "-0" and keep full precision.
        let v = if v == 0.0 { 0.0 } else { v };
        self.g(code, v);
    }
    pub fn p(&mut self, base: i32, p: DVec3) {
        self.f(base, p.x);
        self.f(base + 10, p.y);
        self.f(base + 20, p.z);
    }
    pub fn normal(&mut self, n: DVec3) {
        if (n - DVec3::Z).length() > 1e-12 {
            self.p(210, n);
        }
    }
}

pub(crate) fn to_ocs(p: DVec3, n: DVec3) -> DVec3 {
    let (ax, ay) = ocs_axes(n);
    DVec3::new(p.dot(ax), p.dot(ay), p.dot(n))
}

fn block_begin(b: &mut Out, name: &str) {
    b.g(0, "BLOCK");
    b.g(8, "0");
    b.g(2, name);
    b.g(70, 1);
    b.p(10, DVec3::ZERO);
    b.g(3, name);
}

/// Lines and filled triangles on layer 0, colour BYBLOCK, so the
/// reference's layer and colour show.
fn block_geometry(b: &mut Out, l: &crate::entities::drawing::text::Layout) {
    for s in &l.strokes {
        for w in s.windows(2) {
            b.g(0, "LINE");
            b.g(8, "0");
            b.g(62, 0);
            b.p(10, w[0]);
            b.p(11, w[1]);
        }
    }
    for t in &l.tris {
        // SOLID corners are in OCS; a triangle repeats its last corner.
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(DVec3::Z);
        b.g(0, "SOLID");
        b.g(8, "0");
        b.g(62, 0);
        for (k, p) in [t[0], t[1], t[2], t[2]].iter().enumerate() {
            b.p(10 + k as i32, to_ocs(*p, n));
        }
        b.normal(n);
    }
}

pub fn write_r12(doc: &Document) -> Vec<u8> {
    let mut o = Out(String::new());
    o.g(0, "SECTION");
    o.g(2, "HEADER");
    o.g(9, "$ACADVER");
    o.g(1, "AC1009");
    o.g(9, "$DWGCODEPAGE");
    o.g(3, "ANSI_949");
    if let Some((lo, hi)) = doc.bounds() {
        o.g(9, "$EXTMIN");
        o.p(10, lo);
        o.g(9, "$EXTMAX");
        o.p(10, hi);
    }
    o.g(9, "$LTSCALE");
    o.f(40, doc.ltscale);
    o.g(9, "$CLAYER");
    o.g(8, doc.layers.get(doc.current_layer).map(|l| l.name.as_str()).unwrap_or("0"));
    o.g(0, "ENDSEC");

    o.g(0, "SECTION");
    o.g(2, "TABLES");
    o.g(0, "TABLE");
    o.g(2, "LTYPE");
    o.g(70, 1 + doc.linetypes.len());
    o.g(0, "LTYPE");
    o.g(2, "CONTINUOUS");
    o.g(70, 0);
    o.g(3, "Solid line");
    o.g(72, 65);
    o.g(73, 0);
    o.f(40, 0.0);
    for lt in &doc.linetypes {
        o.g(0, "LTYPE");
        ltype_body(&mut o, lt, false);
    }
    o.g(0, "ENDTAB");
    o.g(0, "TABLE");
    o.g(2, "STYLE");
    o.g(70, doc.styles.len());
    for st in &doc.styles {
        o.g(0, "STYLE");
        o.g(2, &st.name);
        o.g(70, 0);
        o.f(40, st.height);
        o.f(41, st.width);
        o.f(50, st.oblique.to_degrees());
        o.g(71, 0);
        o.f(42, doc.text_height);
        o.g(3, &st.font);
        o.g(4, &st.bigfont);
    }
    o.g(0, "ENDTAB");
    o.g(0, "TABLE");
    o.g(2, "LAYER");
    o.g(70, doc.layers.len());
    for l in &doc.layers {
        o.g(0, "LAYER");
        o.g(2, &l.name);
        o.g(70, 0);
        let c = l.color.to_aci() as i32;
        o.g(62, if l.visible { c } else { -c });
        o.g(6, layer_linetype(doc, l));
    }
    o.g(0, "ENDTAB");
    o.g(0, "ENDSEC");

    let ent_start = o.0.len();
    let mut blocks = Out(String::new());
    let mut anon = 0usize;
    o.g(0, "SECTION");
    o.g(2, "ENTITIES");
    // R12 copies here are for old programs: inserts go in opened up.
    // Solids go in as their faces: R12 has no solids.
    let flat: Vec<crate::entities::drawing::model::Entity> = flatten_inserts(doc.model_entities())
        .into_iter()
        .map(|mut e| {
            if let Geom::Solid(s) = &e.geom {
                e.geom = Geom::Mesh(crate::entities::drawing::solid::as_mesh_faces(s));
            }
            e
        })
        .collect();
    for e in &flat {
        let layer = doc.layers.get(e.layer).map(|l| l.name.as_str()).unwrap_or("0");
        let lt = entity_linetype(doc, &e.linetype);
        let head = |o: &mut Out, kind: &str| {
            o.g(0, kind);
            o.g(8, layer);
            if let Some(lt) = lt {
                o.g(6, lt);
            }
            match e.color {
                EntColor::ByLayer => {}
                EntColor::ByBlock => o.g(62, 0),
                EntColor::Color(c) => o.g(62, c.to_aci()),
            }
        };
        match &e.geom {
            Geom::Insert(_) | Geom::Solid(_) | Geom::Viewport(_) => {}
            Geom::Point(p) => {
                head(&mut o, "POINT");
                o.p(10, *p);
            }
            Geom::Line(a, b) => {
                head(&mut o, "LINE");
                o.p(10, *a);
                o.p(11, *b);
            }
            Geom::XLine { base, dir, ray } => {
                // R12 has no endless lines: one that runs well past the drawing.
                let reach = doc.bounds().map_or(1e5, |(lo, hi)| (hi - lo).length().max(1.0) * 10.0);
                let d = dir.normalize_or(DVec3::X) * reach;
                head(&mut o, "LINE");
                o.p(10, if *ray { *base } else { *base - d });
                o.p(11, *base + d);
            }
            Geom::Circle { center, radius, normal } => {
                head(&mut o, "CIRCLE");
                o.p(10, to_ocs(*center, *normal));
                o.f(40, *radius);
                o.normal(*normal);
            }
            Geom::Arc { center, radius, start, end, normal } => {
                head(&mut o, "ARC");
                o.p(10, to_ocs(*center, *normal));
                o.f(40, *radius);
                o.f(50, start.to_degrees().rem_euclid(360.0));
                o.f(51, end.to_degrees().rem_euclid(360.0));
                o.normal(*normal);
            }
            Geom::Polyline { verts, normal, closed } => {
                head(&mut o, "POLYLINE");
                o.g(66, 1);
                let elev = verts.first().map(|v| v.pos.dot(*normal)).unwrap_or(0.0);
                o.p(10, DVec3::new(0.0, 0.0, elev));
                o.g(70, if *closed { 1 } else { 0 });
                o.normal(*normal);
                for v in verts {
                    o.g(0, "VERTEX");
                    o.g(8, layer);
                    let q = to_ocs(v.pos, *normal);
                    o.f(10, q.x);
                    o.f(20, q.y);
                    o.f(30, elev);
                    if v.bulge != 0.0 {
                        o.f(42, v.bulge);
                    }
                }
                o.g(0, "SEQEND");
                o.g(8, layer);
            }
            Geom::Text(t) => {
                // R12 has no MTEXT: multi-line text becomes one TEXT per line.
                let lines: Vec<(String, DVec3, u8)> = if t.mtext || t.text.contains('\n') {
                    crate::entities::drawing::text::export_lines(t).into_iter().map(|(s, p)| (s, p, 0)).collect()
                } else {
                    vec![(t.text.clone(), t.pos, t.valign)]
                };
                for (line, p, valign) in lines {
                    if line.is_empty() {
                        continue;
                    }
                    head(&mut o, "TEXT");
                    let q = to_ocs(p, t.normal);
                    o.p(10, q);
                    o.f(40, t.height);
                    o.g(1, crate::entities::drawing::text::encode_text_codes(&line));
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
                    if valign != 0 {
                        o.g(73, valign);
                    }
                }
            }
            Geom::AttDef(a) => {
                let t = &a.text;
                head(&mut o, "ATTDEF");
                let q = to_ocs(t.pos, t.normal);
                o.p(10, q);
                o.f(40, t.height);
                o.g(1, crate::entities::drawing::text::encode_text_codes(t.text.lines().next().unwrap_or("")));
                o.g(3, &a.prompt);
                o.g(2, &a.tag);
                o.g(70, a.flags);
                if t.rotation != 0.0 {
                    o.f(50, t.rotation.to_degrees().rem_euclid(360.0));
                }
                if (t.width - 1.0).abs() > 1e-12 {
                    o.f(41, t.width);
                }
                o.g(7, &t.style);
                if t.halign != 0 || t.valign != 0 {
                    o.g(72, t.halign);
                    o.p(11, q);
                }
                o.normal(t.normal);
                if t.valign != 0 {
                    o.g(74, t.valign);
                }
            }
            Geom::Ellipse(_) | Geom::Spline(_) | Geom::Image(_) | Geom::Wipeout(_) => {
                // R12 has neither: a 3D polyline through the curve. Images
                // and wipeouts keep only their outline.
                let closed = match &e.geom {
                    Geom::Ellipse(el) => el.is_closed(),
                    Geom::Spline(sp) => sp.closed,
                    Geom::Image(_) | Geom::Wipeout(_) => true,
                    _ => false,
                };
                let mut pts = crate::entities::drawing::geom::strips(&e.geom).into_iter().next().unwrap_or_default();
                if closed && pts.len() > 2 && pts[0].distance(*pts.last().unwrap()) < 1e-9 {
                    pts.pop();
                }
                head(&mut o, "POLYLINE");
                o.g(66, 1);
                o.p(10, DVec3::ZERO);
                o.g(70, if closed { 9 } else { 8 });
                for p in pts {
                    o.g(0, "VERTEX");
                    o.g(8, layer);
                    o.p(10, p);
                    o.g(70, 32);
                }
                o.g(0, "SEQEND");
                o.g(8, layer);
            }
            Geom::Hatch(h) => {
                // R12 keeps hatches as anonymous blocks of lines and solids.
                anon += 1;
                let name = format!("*X{anon}");
                let l = crate::entities::drawing::hatch::layout(h);
                block_begin(&mut blocks, &name);
                block_geometry(&mut blocks, &l);
                blocks.g(0, "ENDBLK");
                blocks.g(8, "0");
                head(&mut o, "INSERT");
                o.g(2, &name);
                o.p(10, DVec3::ZERO);
            }
            Geom::Tolerance(t) => {
                // R12 has no tolerance frames: lines and TEXT in a block.
                anon += 1;
                let name = format!("*X{anon}");
                let l = crate::entities::drawing::tolerance::layout(t);
                let frame = crate::entities::drawing::text::Layout { strokes: l.strokes[..l.frame].to_vec(), tris: Vec::new(), corners: l.corners };
                block_begin(&mut blocks, &name);
                block_geometry(&mut blocks, &frame);
                for x in &l.texts {
                    blocks.g(0, "TEXT");
                    blocks.g(8, "0");
                    blocks.g(62, 0);
                    blocks.p(10, to_ocs(x.pos, x.normal));
                    blocks.f(40, x.height);
                    blocks.g(1, crate::entities::drawing::text::encode_text_codes(&x.text));
                    if x.rotation != 0.0 {
                        blocks.f(50, x.rotation.to_degrees().rem_euclid(360.0));
                    }
                    blocks.g(7, &x.style);
                    blocks.normal(x.normal);
                }
                blocks.g(0, "ENDBLK");
                blocks.g(8, "0");
                head(&mut o, "INSERT");
                o.g(2, &name);
                o.p(10, DVec3::ZERO);
            }
            Geom::Dim(d) => {
                anon += 1;
                let name = format!("*D{anon}");
                let mut l = crate::entities::drawing::dim::layout(d);
                // The text goes in as TEXT, not as glyph outlines.
                let t = crate::entities::drawing::dim::text_of(d);
                let tl = crate::entities::drawing::text::layout(&t);
                l.strokes.truncate(l.strokes.len() - tl.strokes.len());
                l.tris.truncate(l.tris.len() - tl.tris.len());
                block_begin(&mut blocks, &name);
                block_geometry(&mut blocks, &l);
                blocks.g(0, "TEXT");
                blocks.g(8, "0");
                blocks.g(62, 0);
                let q = to_ocs(t.pos, t.normal);
                blocks.p(10, q);
                blocks.f(40, t.height);
                blocks.g(1, crate::entities::drawing::text::encode_text_codes(&t.text));
                blocks.f(50, t.rotation.to_degrees().rem_euclid(360.0));
                blocks.g(7, &t.style);
                blocks.g(72, 1);
                blocks.p(11, q);
                blocks.normal(t.normal);
                blocks.g(0, "ENDBLK");
                blocks.g(8, "0");
                head(&mut o, "DIMENSION");
                o.g(2, &name);
                let (chord, far, leader) = crate::entities::drawing::dim::radial_points(d);
                o.p(
                    10,
                    match d.kind {
                        crate::entities::drawing::model::DimKind::Diameter => far,
                        crate::entities::drawing::model::DimKind::Radius => d.a,
                        _ => d.at,
                    },
                );
                o.p(11, crate::entities::drawing::dim::text_middle(d));
                o.g(70, d.kind.dxf());
                if !d.text.is_empty() {
                    o.g(1, &d.text);
                }
                match d.kind {
                    crate::entities::drawing::model::DimKind::Linear | crate::entities::drawing::model::DimKind::Aligned => {
                        o.p(13, d.a);
                        o.p(14, d.b);
                    }
                    crate::entities::drawing::model::DimKind::Angular => {
                        o.p(13, d.a);
                        o.p(14, d.b);
                        o.p(15, d.c);
                    }
                    _ => {
                        o.p(15, chord);
                        o.f(40, leader);
                    }
                }
                if d.kind == crate::entities::drawing::model::DimKind::Linear {
                    o.f(50, d.angle.to_degrees());
                }
                o.normal(d.normal);
            }
            Geom::Mesh(faces) if faces.len() == 1 => {
                let f = &faces[0];
                head(&mut o, "3DFACE");
                for (k, p) in f.pts.iter().enumerate() {
                    o.p(10 + k as i32, *p);
                }
                if f.hidden != 0 {
                    o.g(70, f.hidden);
                }
            }
            Geom::Mesh(faces) => {
                // Polyface mesh with shared vertices.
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
                head(&mut o, "POLYLINE");
                o.g(66, 1);
                o.p(10, DVec3::ZERO);
                o.g(70, 64);
                o.g(71, verts.len());
                o.g(72, recs.len());
                for p in &verts {
                    o.g(0, "VERTEX");
                    o.g(8, layer);
                    o.p(10, *p);
                    o.g(70, 192);
                }
                for r in &recs {
                    o.g(0, "VERTEX");
                    o.g(8, layer);
                    o.p(10, DVec3::ZERO);
                    o.g(70, 128);
                    for (k, i) in r.iter().enumerate() {
                        o.g(71 + k as i32, i);
                    }
                }
                o.g(0, "SEQEND");
                o.g(8, layer);
            }
        }
    }
    o.g(0, "ENDSEC");
    o.g(0, "EOF");
    if !blocks.0.is_empty() {
        let mut sec = Out(String::new());
        sec.g(0, "SECTION");
        sec.g(2, "BLOCKS");
        sec.0.push_str(&blocks.0);
        sec.g(0, "ENDSEC");
        o.0.insert_str(ent_start, &sec.0);
    }

    encode_cp949(&o.0)
}

/// An LTYPE record from its name on (after the handle and subclasses).
pub(crate) fn ltype_body(o: &mut Out, lt: &crate::entities::drawing::model::Linetype, r2000: bool) {
    o.g(2, &lt.name);
    o.g(70, 0);
    o.g(3, &lt.desc);
    o.g(72, 65);
    o.g(73, lt.dashes.len());
    o.f(40, lt.dashes.iter().map(|d| d.abs()).sum::<f64>());
    for d in &lt.dashes {
        o.f(49, *d);
        if r2000 {
            o.g(74, 0);
        }
    }
}

/// What a layer's linetype is written as: a defined name or Continuous.
pub(crate) fn layer_linetype<'a>(doc: &'a Document, l: &'a crate::entities::drawing::model::Layer) -> &'a str {
    doc.linetype(&l.linetype).map_or("CONTINUOUS", |lt| lt.name.as_str())
}

/// An entity's linetype group 6, if it is not BYLAYER. Names the file
/// does not define are left as BYLAYER, so the file stays valid.
pub(crate) fn entity_linetype<'a>(doc: &'a Document, name: &'a str) -> Option<&'a str> {
    if name.is_empty() || name.eq_ignore_ascii_case("BYLAYER") {
        None
    } else if name.eq_ignore_ascii_case("BYBLOCK") {
        Some("BYBLOCK")
    } else if crate::entities::drawing::linetype::is_continuous(name) {
        Some("CONTINUOUS")
    } else {
        doc.linetype(name).map(|l| l.name.as_str())
    }
}

/// Entities with every insert replaced by what it shows, each on its
/// resolved layer and colour.
pub(crate) fn flatten_inserts(ents: &[crate::entities::drawing::model::Entity]) -> Vec<crate::entities::drawing::model::Entity> {
    let mut out = Vec::new();
    for e in ents {
        match &e.geom {
            Geom::Insert(ins) => {
                for l in crate::entities::drawing::block::leaves(ins) {
                    let layer = l.layer.unwrap_or(e.layer);
                    let color = if l.color == EntColor::ByBlock || (l.color == EntColor::ByLayer && l.layer.is_none()) { e.color } else { l.color };
                    let mut n = crate::entities::drawing::model::Entity::new(layer, color, l.geom);
                    n.linetype = if l.linetype.eq_ignore_ascii_case("BYBLOCK") { e.linetype.clone() } else { l.linetype };
                    n.ltscale = e.ltscale * l.ltscale;
                    out.push(n);
                }
            }
            _ => out.push(e.clone()),
        }
    }
    out
}

/// Code page 949 bytes; characters it lacks become DXF `\U+XXXX` escapes,
/// which AutoCAD and other readers turn back into the character.
pub(crate) fn encode_cp949(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c as u8);
            continue;
        }
        let (b, _, bad) = encoding_rs::EUC_KR.encode(c.encode_utf8(&mut buf));
        if bad {
            let u = c as u32;
            let esc = if u <= 0xFFFF { format!("\\U+{u:04X}") } else { "?".to_string() };
            out.extend_from_slice(esc.as_bytes());
        } else {
            out.extend_from_slice(&b);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::drawing::model::{Color, Entity, MeshFace, PolyVertex};
    use crate::entities::drawing::geom;

    #[test]
    fn text_round_trip() {
        let mut doc = Document::default();
        let st = doc.current_text_style();
        let mut t = crate::entities::drawing::model::Text::new("거실 ⌀300 50%".into(), DVec3::new(5.0, 6.0, 0.0), 2.5, &st);
        t.rotation = 0.5;
        t.halign = 1;
        t.valign = 2;
        doc.entities.push(Entity::new(0, EntColor::ByLayer, Geom::Text(Box::new(t.clone()))));
        let (back, _) = crate::entities::drawing::api::dxf::load(&write_r12(&doc)).unwrap();
        let Geom::Text(r) = &back.entities[0].geom else { panic!() };
        assert_eq!(r.text, t.text);
        assert!((r.pos - t.pos).length() < 1e-9);
        assert!((r.rotation - 0.5).abs() < 1e-9);
        assert_eq!((r.halign, r.valign), (1, 2));
        assert_eq!(r.font, st.font);
        assert_eq!(back.styles[0].bigfont, "whgtxt.shx");
    }

    #[test]
    fn round_trip() {
        let mut doc = Document::default();
        let wall = doc.layer_index("벽체");
        doc.layers[wall].color = Color::Aci(1);
        let ent = |layer, geom| Entity::new(layer, EntColor::ByLayer, geom);
        doc.entities.push(ent(wall, Geom::Line(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0))));
        doc.entities.push(ent(0, Geom::Arc { center: DVec3::new(1.0, 2.0, 3.0), radius: 4.0, start: 0.5, end: 2.0, normal: DVec3::new(0.0, -1.0, 0.0) }));
        doc.entities.push(ent(
            0,
            Geom::Polyline {
                verts: vec![PolyVertex { pos: DVec3::ZERO, bulge: 1.0 }, PolyVertex { pos: DVec3::new(2.0, 0.0, 0.0), bulge: 0.0 }],
                normal: DVec3::Z,
                closed: false,
            },
        ));
        let cube = geom::make_box(DVec3::ZERO, DVec3::new(1.0, 1.0, 0.0), DVec3::Z, 1.0);
        doc.entities.push(ent(0, cube.clone()));
        doc.entities.push(ent(0, Geom::Mesh(vec![MeshFace { pts: [DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Y], hidden: 2 }])));

        let (back, _) = crate::entities::drawing::api::dxf::load(&write_r12(&doc)).unwrap();
        assert_eq!(back.entities.len(), doc.entities.len());
        assert_eq!(back.layers[back.entities[0].layer].name, "벽체");
        for (a, b) in doc.entities.iter().zip(&back.entities) {
            let (sa, sb) = (geom::strips(&a.geom), geom::strips(&b.geom));
            assert_eq!(sa.len(), sb.len(), "{:?}", a.geom.kind_name());
            for (x, y) in sa.iter().flatten().zip(sb.iter().flatten()) {
                assert!(x.distance(*y) < 1e-9, "{} {x} vs {y}", a.geom.kind_name());
            }
        }
    }
}
