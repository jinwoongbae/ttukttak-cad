//! The drawing as JSON for an assistant (or a script) to read, and the
//! small edits both the MCP server and `--script` offer.

use crate::entities::drawing::model::{Color, Document, EntColor, Entity, Geom, Rgb, geom_bounds};
use crate::entities::session::{LogKind, Session};
use glam::DVec3;
use serde_json::{Value, json};

/// Coordinates rounded so the numbers stay readable.
fn num(v: f64) -> Value {
    let r = (v * 1e4).round() / 1e4;
    json!(if r == 0.0 { 0.0 } else { r })
}

fn pt(p: DVec3) -> Value {
    if p.z.abs() < 1e-9 { json!([num(p.x), num(p.y)]) } else { json!([num(p.x), num(p.y), num(p.z)]) }
}

pub fn color(c: Color) -> Value {
    match c {
        Color::Aci(i) => json!(i),
        Color::Rgb(Rgb(r, g, b)) => json!(format!("#{r:02x}{g:02x}{b:02x}")),
    }
}

fn ent_color(c: EntColor) -> Value {
    match c {
        EntColor::ByLayer => json!("bylayer"),
        EntColor::ByBlock => json!("byblock"),
        EntColor::Color(c) => color(c),
    }
}

/// "bylayer", "byblock", an ACI number 1-255 ("1" = 빨강) or "#rrggbb".
pub fn parse_ent_color(v: &Value) -> Result<EntColor, String> {
    if let Some(s) = v.as_str() {
        match s.to_ascii_lowercase().as_str() {
            "bylayer" => return Ok(EntColor::ByLayer),
            "byblock" => return Ok(EntColor::ByBlock),
            _ => {}
        }
    }
    parse_color(v).map(EntColor::Color)
}

pub fn parse_color(v: &Value) -> Result<Color, String> {
    let aci = |n: i64| if (1..=255).contains(&n) { Ok(Color::Aci(n as u8)) } else { Err(format!("색 번호는 1~255: {n}")) };
    match v {
        Value::Number(n) => aci(n.as_i64().unwrap_or(0)),
        Value::String(s) => {
            let s = s.trim();
            if let Some(h) = s.strip_prefix('#') {
                let n = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6).ok_or(format!("색은 #rrggbb: {s}"))?;
                return Ok(Color::Rgb(Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)));
            }
            let named = match s {
                "빨강" | "red" => 1,
                "노랑" | "yellow" => 2,
                "초록" | "green" => 3,
                "하늘" | "cyan" => 4,
                "파랑" | "blue" => 5,
                "자홍" | "magenta" => 6,
                "흰색" | "white" | "검정" | "black" => 7,
                "회색" | "gray" | "grey" => 8,
                _ => s.parse::<i64>().map_err(|_| format!("알 수 없는 색: {s}"))?,
            };
            aci(named)
        }
        _ => Err("색은 번호(1~255)나 \"#rrggbb\"".into()),
    }
}

/// One entity: its number, kind, layer, colour and the numbers that say
/// where it is.
pub fn entity(doc: &Document, i: usize, e: &Entity) -> Value {
    let mut v = json!({
        "index": i,
        "kind": e.geom.kind_name(),
        "layer": doc.layers.get(e.layer).map(|l| l.name.as_str()).unwrap_or(""),
        "color": ent_color(e.color),
    });
    if !e.linetype.is_empty() {
        v["linetype"] = json!(e.linetype);
    }
    let o = v.as_object_mut().unwrap();
    match &e.geom {
        Geom::Point(p) => {
            o.insert("at".into(), pt(*p));
        }
        Geom::Line(a, b) => {
            o.insert("from".into(), pt(*a));
            o.insert("to".into(), pt(*b));
            o.insert("length".into(), num(a.distance(*b)));
        }
        Geom::Circle { center, radius, .. } => {
            o.insert("center".into(), pt(*center));
            o.insert("radius".into(), num(*radius));
        }
        Geom::Arc { center, radius, start, end, .. } => {
            o.insert("center".into(), pt(*center));
            o.insert("radius".into(), num(*radius));
            o.insert("start_deg".into(), num(start.to_degrees()));
            o.insert("end_deg".into(), num(end.to_degrees()));
        }
        Geom::Polyline { verts, closed, .. } => {
            o.insert("closed".into(), json!(closed));
            o.insert("vertices".into(), json!(verts.len()));
            let shown: Vec<Value> = verts.iter().take(16).map(|v| pt(v.pos)).collect();
            o.insert("points".into(), json!(shown));
            if verts.iter().any(|v| v.bulge != 0.0) {
                o.insert("has_arcs".into(), json!(true));
            }
        }
        Geom::Text(t) => {
            o.insert("text".into(), json!(t.text));
            o.insert("at".into(), pt(t.pos));
            o.insert("height".into(), num(t.height));
            if t.rotation != 0.0 {
                o.insert("rotation_deg".into(), num(t.rotation.to_degrees()));
            }
        }
        Geom::Ellipse(el) => {
            o.insert("center".into(), pt(el.center));
            o.insert("major_axis".into(), pt(el.major));
            o.insert("ratio".into(), num(el.ratio));
        }
        Geom::Hatch(h) => {
            o.insert("pattern".into(), json!(if h.solid { "SOLID" } else { h.pattern.as_str() }));
            o.insert("loops".into(), json!(h.loops.len()));
        }
        Geom::Dim(d) => {
            o.insert("from".into(), pt(d.a));
            o.insert("to".into(), pt(d.b));
            if !d.text.is_empty() {
                o.insert("text".into(), json!(d.text));
            }
        }
        Geom::Insert(ins) => {
            o.insert("block".into(), json!(ins.block.name));
            o.insert("at".into(), pt(ins.pos));
            if ins.scale != DVec3::ONE {
                o.insert("scale".into(), pt(ins.scale));
            }
            if ins.rotation != 0.0 {
                o.insert("rotation_deg".into(), num(ins.rotation.to_degrees()));
            }
        }
        _ => {}
    }
    if let Some((lo, hi)) = geom_bounds(&e.geom) {
        o.insert("bounds".into(), json!([pt(lo), pt(hi)]));
    }
    v
}

/// What the drawing holds: file, counts, bounds, layers, selection and
/// what the command line is asking.
pub fn summary(s: &Session) -> Value {
    let d = &s.doc;
    let layers: Vec<Value> = d
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let count = d.entities.iter().filter(|e| e.layer == i).count();
            let mut v = json!({"name": l.name, "color": color(l.color), "visible": l.visible, "entities": count});
            if !l.linetype.is_empty() {
                v["linetype"] = json!(l.linetype);
            }
            v
        })
        .collect();
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for e in &d.entities {
        let k = e.geom.kind_name();
        match kinds.iter_mut().find(|(n, _)| *n == k) {
            Some(x) => x.1 += 1,
            None => kinds.push((k, 1)),
        }
    }
    json!({
        "file": s.path.as_ref().map(|p| p.display().to_string()),
        "unsaved_changes": s.modified,
        "entities": d.entities.len(),
        "kinds": kinds.into_iter().map(|(k, n)| json!({"kind": k, "count": n})).collect::<Vec<_>>(),
        "bounds": d.bounds().map(|(lo, hi)| json!([pt(lo), pt(hi)])),
        "layers": layers,
        "current_layer": d.layers.get(d.current_layer).map(|l| l.name.as_str()),
        "blocks": d.blocks.iter().map(|b| b.name.as_str()).filter(|n| !n.starts_with('*')).collect::<Vec<_>>(),
        "sheets": d.layouts.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        "selected": s.sel.iter().collect::<Vec<_>>(),
        "prompt": s.prompt(),
    })
}

/// Entities `offset..offset+limit`, of one layer if named.
pub fn entities(d: &Document, layer: Option<&str>, offset: usize, limit: usize) -> Value {
    let matching: Vec<usize> = (0..d.entities.len()).filter(|&i| layer.is_none_or(|n| d.layers.get(d.entities[i].layer).is_some_and(|l| l.name == n))).collect();
    let items: Vec<Value> = matching.iter().skip(offset).take(limit).map(|&i| entity(d, i, &d.entities[i])).collect();
    json!({"total": matching.len(), "offset": offset, "shown": items.len(), "entities": items})
}

/// Makes or changes a layer (an undoable edit); returns whether it was
/// there already.
pub fn set_layer(s: &mut Session, name: &str, color: Option<Color>, linetype: Option<&str>, visible: Option<bool>, current: bool) -> bool {
    let existed = s.doc.layers.iter().any(|l| l.name == name);
    s.edit_doc(None, |d: &mut Document| {
        let i = d.layer_index(name);
        if let Some(c) = color {
            d.layers[i].color = c;
        }
        if let Some(lt) = linetype {
            let lt = if lt.eq_ignore_ascii_case("continuous") { "" } else { lt };
            if !lt.is_empty() {
                d.ensure_linetype(lt);
            }
            d.layers[i].linetype = lt.to_string();
        }
        if let Some(v) = visible {
            d.layers[i].visible = v;
        }
        if current {
            d.current_layer = i;
        }
    });
    existed
}

/// The command line's log as text: "> " before what was typed, "오류: "
/// before errors. Also how many errors there were.
pub fn log_text(s: &Session) -> (String, usize) {
    let mut out = String::new();
    let mut errors = 0;
    for (k, l) in &s.log {
        out.push_str(match k {
            LogKind::Input => "> ",
            LogKind::Info => "",
            LogKind::Error => {
                errors += 1;
                "오류: "
            }
        });
        out.push_str(l);
        out.push('\n');
    }
    (out, errors)
}
