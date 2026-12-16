//! Dimensions: linear, aligned, angular, diameter and radius. Each is
//! drawn as extension lines, a dimension line or arc, arrows and text.

use crate::doc::{Dim, DimKind, Text, TextStyle, ocs_axes};
use crate::text::Layout;
use glam::DVec3;
use std::f64::consts::{FRAC_PI_2, TAU};

fn plane(d: &Dim) -> (DVec3, DVec3, DVec3) {
    let n = d.normal.normalize_or(DVec3::Z);
    let (ox, oy) = ocs_axes(n);
    (n, ox, oy)
}

/// In-plane unit vector from `from` towards `to` (x axis if they meet).
fn toward(d: &Dim, from: DVec3, to: DVec3) -> DVec3 {
    let (n, ox, _) = plane(d);
    let v = to - from;
    let v = v - n * v.dot(n);
    if v.length() > 1e-12 { v.normalize() } else { ox }
}

fn flat_len(d: &Dim, v: DVec3) -> f64 {
    let (n, _, _) = plane(d);
    (v - n * v.dot(n)).length()
}

/// Measurement direction of a linear or aligned dimension.
pub fn direction(d: &Dim) -> DVec3 {
    let (n, ox, oy) = plane(d);
    if d.kind == DimKind::Aligned {
        let v = d.b - d.a;
        let v = v - n * v.dot(n);
        if v.length() > 1e-12 {
            return v.normalize();
        }
    }
    ox * d.angle.cos() + oy * d.angle.sin()
}

/// Start angle and CCW sweep of an angular dimension's arc: the side of
/// the vertex that `at` lies on.
pub fn angular_span(d: &Dim) -> (f64, f64) {
    let (_, ox, oy) = plane(d);
    let ang = |p: DVec3| {
        let v = p - d.c;
        v.dot(oy).atan2(v.dot(ox))
    };
    let (ta, tb, tt) = (ang(d.a), ang(d.b), ang(d.at));
    let s = (tb - ta).rem_euclid(TAU);
    if (tt - ta).rem_euclid(TAU) <= s { (ta, s) } else { (tb, TAU - s) }
}

pub fn measurement(d: &Dim) -> f64 {
    match d.kind {
        DimKind::Linear | DimKind::Aligned => (d.b - d.a).dot(direction(d)).abs(),
        DimKind::Radius => flat_len(d, d.b - d.a),
        DimKind::Diameter => 2.0 * flat_len(d, d.b - d.a),
        DimKind::Angular => angular_span(d).1.to_degrees(),
    }
}

/// Compact number: up to 2 decimals, trailing zeros dropped.
pub fn format_value(v: f64) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

pub fn label(d: &Dim) -> String {
    let n = format_value(measurement(d));
    let v = match d.kind {
        DimKind::Radius => format!("R{n}"),
        DimKind::Diameter => format!("⌀{n}"),
        DimKind::Angular => format!("{n}°"),
        _ => n,
    };
    if d.text.is_empty() { v } else { d.text.replace("<>", &v) }
}

/// Text centred on `mid`, reading along `dir` (flipped to stay readable),
/// standing `lift` text heights off the line on its upper side.
fn text_along(d: &Dim, mid: DVec3, dir: DVec3, lift: f64) -> Text {
    let (n, ox, oy) = plane(d);
    let mut ru = dir;
    let ang = ru.dot(oy).atan2(ru.dot(ox));
    if ang > FRAC_PI_2 + 1e-9 || ang <= -FRAC_PI_2 + 1e-9 {
        ru = -ru;
    }
    let up = n.cross(ru);
    let style = TextStyle { name: d.style.clone(), font: d.font.clone(), bigfont: d.bigfont.clone(), ..Default::default() };
    let mut t = Text::new(label(d), mid + up * d.height * lift, d.height, &style);
    t.normal = d.normal;
    t.rotation = ru.dot(oy).atan2(ru.dot(ox));
    t.halign = 1;
    t
}

fn text_width(d: &Dim) -> f64 {
    crate::text::measure(&text_along(d, d.a, DVec3::X, 0.0))
}

/// Radial dimensions: (direction to `at`, radius, leader end).
fn radial(d: &Dim) -> (DVec3, f64, DVec3) {
    let u = toward(d, d.a, d.at);
    let r = flat_len(d, d.b - d.a);
    let l = flat_len(d, d.at - d.a);
    let arrow = d.height;
    // Outside the circle the leader runs on far enough to carry the text.
    let end = if l <= r { d.a + u * r } else { d.a + u * l.max(r + arrow * 1.5 + text_width(d) + d.height * 0.5) };
    (u, r, end)
}

/// DXF points of a radial dimension: (chord point on the circle towards
/// the text, the opposite chord point, leader length).
pub fn radial_points(d: &Dim) -> (DVec3, DVec3, f64) {
    let (u, r, end) = radial(d);
    (d.a + u * r, d.a - u * r, flat_len(d, end - d.a) - r)
}

/// Where the arc of an angular dimension is.
fn arc_point(d: &Dim, r: f64, t: f64) -> DVec3 {
    let (_, ox, oy) = plane(d);
    d.c + (ox * t.cos() + oy * t.sin()) * r
}

/// The text entity a dimension shows.
pub fn text_of(d: &Dim) -> Text {
    let h = d.height;
    match d.kind {
        DimKind::Linear | DimKind::Aligned => {
            let (u, _, da, db) = frame(d);
            text_along(d, (da + db) * 0.5, u, 0.5)
        }
        DimKind::Radius | DimKind::Diameter => {
            let (u, r, end) = radial(d);
            let l = flat_len(d, end - d.a);
            let mid = if l <= r + 1e-9 {
                if d.kind == DimKind::Radius { d.a + u * (r * 0.5) } else { d.a }
            } else {
                // Centre of the part outside the circle, past the arrow.
                d.a + u * ((r + h + l) * 0.5)
            };
            text_along(d, mid, u, 0.5)
        }
        DimKind::Angular => {
            let (n, ox, oy) = plane(d);
            let (t0, sw) = angular_span(d);
            let r = flat_len(d, d.at - d.c);
            let tm = t0 + sw * 0.5;
            let um = ox * tm.cos() + oy * tm.sin();
            let tangent = n.cross(um);
            // Text sits outside the arc, its baseline on whichever side.
            let t = text_along(d, d.c + um * r, tangent, 0.0);
            let up = n.cross(ox * t.rotation.cos() + oy * t.rotation.sin());
            let lift = if up.dot(um) > 0.0 { 0.5 } else { -1.5 };
            text_along(d, d.c + um * r, tangent, lift)
        }
    }
}

/// Middle of the dimension text (DXF group 11).
pub fn text_middle(d: &Dim) -> DVec3 {
    let l = crate::text::layout(&text_of(d));
    l.corners.iter().copied().sum::<DVec3>() / 4.0
}

/// (measure direction, offset direction, dimension line ends).
fn frame(d: &Dim) -> (DVec3, DVec3, DVec3, DVec3) {
    let u = direction(d);
    let v = d.normal.normalize_or(DVec3::Z).cross(u);
    let da = d.a + v * (d.at - d.a).dot(v);
    let db = d.b + v * (d.at - d.b).dot(v);
    (u, v, da, db)
}

/// Geometry without the text, then the text appended.
pub fn layout(d: &Dim) -> Layout {
    let mut out = Layout::default();
    let h = d.height.max(1e-12);
    let (gap, ext, arrow) = (h * 0.35, h * 0.7, h * 1.0);
    let n = d.normal.normalize_or(DVec3::Z);
    // Arrow with its point at `tip`, pointing along `dir`.
    let arrowhead = |out: &mut Layout, tip: DVec3, dir: DVec3| {
        let w = n.cross(dir) * arrow / 6.0;
        let base = tip - dir * arrow;
        out.tris.push([tip, base + w, base - w]);
    };
    match d.kind {
        DimKind::Linear | DimKind::Aligned => {
            let (_, v, da, db) = frame(d);
            for (p, q) in [(d.a, da), (d.b, db)] {
                let len = (q - p).dot(v);
                let s = if len >= 0.0 { 1.0 } else { -1.0 };
                if len.abs() > gap {
                    out.strokes.push(vec![p + v * s * gap, q + v * s * ext]);
                } else {
                    out.strokes.push(vec![q, q + v * s * ext]);
                }
            }
            let span = da.distance(db);
            let e = if span > 1e-12 { (da - db) / span } else { direction(d) };
            if span >= arrow * 2.5 {
                out.strokes.push(vec![da, db]);
                arrowhead(&mut out, da, e);
                arrowhead(&mut out, db, -e);
            } else {
                out.strokes.push(vec![da + e * arrow * 2.0, db - e * arrow * 2.0]);
                arrowhead(&mut out, da, -e);
                arrowhead(&mut out, db, e);
            }
        }
        DimKind::Radius => {
            let (u, r, end) = radial(d);
            let p = d.a + u * r;
            if flat_len(d, end - d.a) <= r + 1e-9 {
                out.strokes.push(vec![d.a, p]);
                arrowhead(&mut out, p, u);
            } else {
                out.strokes.push(vec![p, end]);
                arrowhead(&mut out, p, -u);
            }
        }
        DimKind::Diameter => {
            let (u, r, end) = radial(d);
            let (p1, p2) = (d.a + u * r, d.a - u * r);
            if flat_len(d, end - d.a) <= r + 1e-9 {
                out.strokes.push(vec![p2, p1]);
            } else {
                out.strokes.push(vec![p2, end]);
            }
            arrowhead(&mut out, p1, u);
            arrowhead(&mut out, p2, -u);
        }
        DimKind::Angular => {
            let (t0, sw) = angular_span(d);
            let r = flat_len(d, d.at - d.c);
            let (_, ox, oy) = plane(d);
            let k = ((sw / TAU) * 96.0).ceil().max(2.0) as usize;
            out.strokes.push((0..=k).map(|i| arc_point(d, r, t0 + sw * i as f64 / k as f64)).collect());
            // Extension lines from the measured points out to the arc.
            for (p, t) in [(d.a, t0), (d.b, t0 + sw)] {
                let u = ox * t.cos() + oy * t.sin();
                let dp = flat_len(d, p - d.c);
                if r > dp + gap {
                    out.strokes.push(vec![d.c + u * (dp + gap), d.c + u * (r + ext)]);
                } else if r < dp - gap {
                    out.strokes.push(vec![d.c + u * (dp - gap), d.c + u * (r - ext).max(0.0)]);
                }
            }
            let (s, e) = (arc_point(d, r, t0), arc_point(d, r, t0 + sw));
            let ts = n.cross(ox * t0.cos() + oy * t0.sin());
            let te = n.cross(ox * (t0 + sw).cos() + oy * (t0 + sw).sin());
            if r * sw >= arrow * 2.5 {
                arrowhead(&mut out, s, -ts);
                arrowhead(&mut out, e, te);
            } else {
                arrowhead(&mut out, s, ts);
                arrowhead(&mut out, e, -te);
            }
        }
    }
    let t = crate::text::layout(&text_of(d));
    out.strokes.extend(t.strokes);
    out.tris.extend(t.tris);
    out.corners = t.corners;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_dimension() {
        let st = TextStyle::default();
        let d = Dim {
            a: DVec3::new(0.0, 0.0, 0.0),
            b: DVec3::new(1234.5, 300.0, 0.0),
            at: DVec3::new(0.0, -500.0, 0.0),
            kind: DimKind::Linear,
            c: DVec3::ZERO,
            angle: 0.0,
            normal: DVec3::Z,
            text: String::new(),
            height: 100.0,
            style: st.name,
            font: st.font,
            bigfont: st.bigfont,
        };
        assert_eq!(label(&d), "1234.5");
        let l = layout(&d);
        // Dimension line at y = -500 from x = 0 to 1234.5.
        assert!(l.strokes.iter().any(|s| s.len() == 2 && (s[0].y + 500.0).abs() < 1e-9 && (s[1].y + 500.0).abs() < 1e-9 && (s[0].x - s[1].x).abs() > 1234.0));
        assert_eq!(l.tris.len() >= 2, true);
        let aligned = Dim { kind: DimKind::Aligned, text: "L=<>".into(), ..d };
        assert_eq!(label(&aligned), format!("L={}", format_value((1234.5f64.powi(2) + 90000.0).sqrt())));
    }

    fn dim(kind: DimKind, a: DVec3, b: DVec3, c: DVec3, at: DVec3) -> Dim {
        let st = TextStyle::default();
        Dim { kind, a, b, c, at, angle: 0.0, normal: DVec3::Z, text: String::new(), height: 2.5, style: st.name, font: st.font, bigfont: st.bigfont }
    }

    #[test]
    fn radial_and_angular() {
        let r = dim(DimKind::Radius, DVec3::ZERO, DVec3::new(0.0, 5.0, 0.0), DVec3::ZERO, DVec3::new(20.0, 0.0, 0.0));
        assert_eq!(label(&r), "R5");
        let l = layout(&r);
        // Leader starts on the circle, towards the text.
        assert!(l.strokes[0][0].distance(DVec3::new(5.0, 0.0, 0.0)) < 1e-9);
        let dd = Dim { kind: DimKind::Diameter, ..r.clone() };
        assert_eq!(label(&dd), "⌀10");
        let (chord, far, _) = radial_points(&dd);
        assert!(chord.distance(DVec3::new(5.0, 0.0, 0.0)) < 1e-9 && far.distance(DVec3::new(-5.0, 0.0, 0.0)) < 1e-9);

        // 90 degrees between +x and +y; on the far side it is 270.
        let a = dim(DimKind::Angular, DVec3::new(10.0, 0.0, 0.0), DVec3::new(0.0, 10.0, 0.0), DVec3::ZERO, DVec3::new(5.0, 5.0, 0.0));
        assert_eq!(label(&a), "90°");
        let far_side = Dim { at: DVec3::new(-5.0, -5.0, 0.0), ..a.clone() };
        assert_eq!(label(&far_side), "270°");
        // The arc runs at the distance of `at` from the vertex.
        let arc = &layout(&a).strokes[0];
        let rr = 50f64.sqrt();
        assert!(arc.iter().all(|p| (p.length() - rr).abs() < 1e-9));
    }
}
