//! Geometric tolerance frames (DXF TOLERANCE, "feature control frames").
//!
//! The content is AutoCAD's code string: `%%v` separates the cells of a
//! row, `^J` starts the next row, and `{\Fgdt;x}` is a symbol of the GDT
//! font (AutoCAD's own, not ours to ship), drawn here as lines instead.

use crate::entities::drawing::model::{Text, TextStyle, Tolerance, ocs_axes};
use glam::{DVec2, DVec3};
use std::f64::consts::{PI, TAU};

/// One piece of a cell: plain text or a GDT symbol letter.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String),
    Symbol(char),
}

/// Rows of cells of items.
pub fn parse(code: &str) -> Vec<Vec<Vec<Item>>> {
    code.split("^J")
        .map(|row| {
            row.split("%%v")
                .map(|cell| {
                    let mut items: Vec<Item> = Vec::new();
                    let mut rest = cell;
                    while !rest.is_empty() {
                        if let Some(r) = rest.strip_prefix("{\\Fgdt;")
                            && let Some(end) = r.find('}')
                        {
                            items.extend(r[..end].chars().filter(|c| !c.is_whitespace()).map(|c| Item::Symbol(c.to_ascii_lowercase())));
                            rest = &r[end + 1..];
                            continue;
                        }
                        // Up to the next symbol, without other formatting braces.
                        let end = rest[1..].find("{\\Fgdt;").map_or(rest.len(), |k| k + 1);
                        let text: String = rest[..end].replace("%%c", "Ø").replace("%%C", "Ø").chars().filter(|c| *c != '{' && *c != '}').collect();
                        if !text.is_empty() {
                            items.push(Item::Text(text));
                        }
                        rest = &rest[end..];
                    }
                    items
                })
                .collect()
        })
        .collect()
}

/// Builds the code string back from rows of cells.
pub fn encode(rows: &[Vec<Vec<Item>>]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    cell.iter()
                        .map(|i| match i {
                            Item::Text(t) => t.clone(),
                            Item::Symbol(c) => format!("{{\\Fgdt;{c}}}"),
                        })
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("%%v")
        })
        .collect::<Vec<_>>()
        .join("^J")
}

/// Modifiers typed as `(M)`, `(L)`, `(S)`, `(P)`; a leading `Ø` is the
/// diameter symbol.
const MODIFIERS: [(char, &str); 4] = [('m', "(M)"), ('l', "(L)"), ('s', "(S)"), ('p', "(P)")];

/// A cell as typed: `Ø0.05(M)`.
pub fn to_user(cell: &[Item]) -> String {
    cell.iter()
        .map(|i| match i {
            Item::Text(t) => t.clone(),
            Item::Symbol('n') => "Ø".into(),
            Item::Symbol(c) => MODIFIERS.iter().find(|(m, _)| m == c).map_or_else(|| format!("{{{c}}}"), |(_, s)| s.to_string()),
        })
        .collect()
}

/// The other way round.
pub fn from_user(s: &str) -> Vec<Item> {
    let mut items = Vec::new();
    let mut text = String::new();
    let mut rest = s.trim();
    let flush = |text: &mut String, items: &mut Vec<Item>| {
        if !text.is_empty() {
            items.push(Item::Text(std::mem::take(text)));
        }
    };
    while let Some(c) = rest.chars().next() {
        let lower = rest.to_ascii_lowercase();
        if let Some((m, tok)) = MODIFIERS.iter().find(|(_, t)| lower.starts_with(&t.to_ascii_lowercase())) {
            flush(&mut text, &mut items);
            items.push(Item::Symbol(*m));
            rest = &rest[tok.len()..];
        } else if matches!(c, 'Ø' | 'ø' | '⌀') || lower.starts_with("%%c") {
            flush(&mut text, &mut items);
            items.push(Item::Symbol('n'));
            rest = &rest[if c == '%' { 3 } else { c.len_utf8() }..];
        } else {
            text.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    flush(&mut text, &mut items);
    items
}

/// The first row as typed: characteristic symbol, tolerance, datums.
pub fn first_row(code: &str) -> (Option<char>, String, Vec<String>) {
    let rows = parse(code);
    let Some(row) = rows.first() else { return (None, String::new(), Vec::new()) };
    let sym = row.first().and_then(|c| c.iter().find_map(|i| if let Item::Symbol(s) = i { Some(*s) } else { None }));
    let tol = row.get(1).map(|c| to_user(c)).unwrap_or_default();
    let datums = row.iter().skip(3).map(|c| to_user(c)).filter(|d| !d.is_empty()).collect();
    (sym, tol, datums)
}

/// Replaces the first row, keeping the second tolerance and other rows.
pub fn set_first_row(code: &str, sym: Option<char>, tol: &str, datums: &[String]) -> String {
    let mut rows = parse(code);
    if rows.is_empty() {
        rows.push(Vec::new());
    }
    let old = std::mem::take(&mut rows[0]);
    let mut row = vec![sym.map(|c| vec![Item::Symbol(c)]).unwrap_or_default(), from_user(tol), old.get(2).cloned().unwrap_or_default()];
    for k in 0..3 {
        row.push(datums.get(k).map(|d| from_user(d)).unwrap_or_default());
    }
    rows[0] = row;
    encode(&rows)
}

/// A characteristic symbol by code (POS), Korean name (위치도) or letter.
pub fn symbol_by_name(s: &str) -> Option<char> {
    let s = s.trim();
    SYMBOLS.iter().find(|(c, name, code)| code.eq_ignore_ascii_case(s) || *name == s || (s.len() == 1 && s.eq_ignore_ascii_case(&c.to_string()))).map(|(c, ..)| *c)
}

/// Names of the characteristic symbols, for menus and properties.
pub const SYMBOLS: &[(char, &str, &str)] = &[
    ('j', "위치도", "POS"),
    ('b', "직각도", "PER"),
    ('f', "평행도", "PAR"),
    ('a', "경사도", "ANG"),
    ('c', "평면도", "FLA"),
    ('u', "진직도", "STR"),
    ('e', "진원도", "CIR"),
    ('g', "원통도", "CYL"),
    ('r', "동심도", "CON"),
    ('i', "대칭도", "SYM"),
    ('k', "선의 윤곽도", "PRL"),
    ('d', "면의 윤곽도", "PRS"),
    ('h', "원주 흔들림", "RUN"),
    ('t', "온 흔들림", "TRU"),
];

pub struct Layout {
    /// Frames, symbols and the text's own strokes.
    pub strokes: Vec<Vec<DVec3>>,
    pub tris: Vec<[DVec3; 3]>,
    /// How many of `strokes` are frames and symbols (the rest is text).
    pub frame: usize,
    /// The text pieces, placed.
    pub texts: Vec<Text>,
    pub corners: [DVec3; 4],
}

/// Lines of a GDT symbol in a cell `h` high, centred on `c` (local 2D).
fn symbol(ch: char, c: DVec2, h: f64) -> Vec<Vec<DVec2>> {
    let s = h * 0.5; // half size of the symbol
    let p = |x: f64, y: f64| c + DVec2::new(x, y) * s;
    let circle = |cx: f64, cy: f64, r: f64| -> Vec<DVec2> { (0..=32).map(|i| p(cx, cy) + DVec2::from_angle(i as f64 / 32.0 * TAU) * r * s).collect() };
    let arc = |r: f64, a0: f64, a1: f64, cy: f64| -> Vec<DVec2> { (0..=24).map(|i| p(0.0, cy) + DVec2::from_angle(a0 + (a1 - a0) * i as f64 / 24.0) * r * s).collect() };
    let arrow = |x: f64| -> Vec<Vec<DVec2>> {
        // A slanted arrow, filled head drawn as a closed triangle.
        let (a, b) = (p(x - 0.45, -0.8), p(x + 0.45, 0.8));
        let d = (b - a).normalize();
        let n = d.perp();
        let w = 0.28 * s;
        vec![vec![a, b], vec![b, b - d * w * 2.0 + n * w, b - d * w * 2.0 - n * w, b]]
    };
    let circled = |letter: Vec<Vec<DVec2>>| {
        let mut v = vec![circle(0.0, 0.0, 0.95)];
        v.extend(letter);
        v
    };
    match ch {
        'a' => vec![vec![p(0.9, -0.7), p(-0.9, -0.7), p(0.7, 0.5)]],
        'b' => vec![vec![p(-0.9, -0.7), p(0.9, -0.7)], vec![p(0.0, -0.7), p(0.0, 0.9)]],
        'c' => vec![vec![p(-0.9, -0.45), p(0.45, -0.45), p(0.9, 0.45), p(-0.45, 0.45), p(-0.9, -0.45)]],
        'd' => {
            let mut a = arc(0.85, 0.0, PI, -0.45);
            a.push(a[0]);
            vec![a]
        }
        'e' => vec![circle(0.0, 0.0, 0.8)],
        'f' => vec![vec![p(-0.75, -0.8), p(-0.05, 0.8)], vec![p(0.05, -0.8), p(0.75, 0.8)]],
        'g' => vec![circle(0.0, 0.0, 0.6), vec![p(-0.95, -0.8), p(-0.25, 0.8)], vec![p(0.25, -0.8), p(0.95, 0.8)]],
        'h' => arrow(0.0),
        'i' => vec![vec![p(-0.9, 0.0), p(0.9, 0.0)], vec![p(-0.55, 0.45), p(0.55, 0.45)], vec![p(-0.55, -0.45), p(0.55, -0.45)]],
        'j' => vec![circle(0.0, 0.0, 0.6), vec![p(-0.95, 0.0), p(0.95, 0.0)], vec![p(0.0, -0.95), p(0.0, 0.95)]],
        'k' => vec![arc(0.85, 0.0, PI, -0.45)],
        'n' => vec![circle(0.0, 0.0, 0.62), vec![p(-0.75, -0.8), p(0.75, 0.8)]],
        'r' => vec![circle(0.0, 0.0, 0.85), circle(0.0, 0.0, 0.42)],
        't' => {
            let mut v = arrow(-0.35);
            v.extend(arrow(0.35));
            v.push(vec![p(-0.8, -0.8), p(0.1, -0.8)]);
            v
        }
        'u' => vec![vec![p(-0.9, 0.0), p(0.9, 0.0)]],
        // Modifiers in a circle: M, L, S, P.
        'm' => circled(vec![vec![p(-0.45, -0.5), p(-0.45, 0.5), p(0.0, -0.1), p(0.45, 0.5), p(0.45, -0.5)]]),
        'l' => circled(vec![vec![p(-0.35, 0.5), p(-0.35, -0.5), p(0.4, -0.5)]]),
        's' => circled(vec![(0..=20).map(|i| {
            // An S from two half circles.
            let t = i as f64 / 20.0;
            if t < 0.5 {
                p(0.0, 0.25) + DVec2::from_angle(PI * 0.15 + (t * 2.0) * PI * 1.1) * 0.25 * s
            } else {
                p(0.0, -0.25) + DVec2::from_angle(PI * 0.5 - ((t - 0.5) * 2.0) * PI * 1.1) * 0.25 * s
            }
        }).collect()]),
        'p' => circled(vec![vec![p(-0.3, -0.5), p(-0.3, 0.5), p(0.15, 0.5), p(0.35, 0.3), p(0.35, 0.1), p(0.15, -0.05), p(-0.3, -0.05)]]),
        _ => vec![vec![p(-0.6, -0.6), p(0.6, -0.6), p(0.6, 0.6), p(-0.6, 0.6), p(-0.6, -0.6)]],
    }
}

/// The frame, its symbols and its text, in the drawing. The insertion
/// point is the middle of the left edge of the first row.
pub fn layout(t: &Tolerance) -> Layout {
    let h = t.height.max(1e-9);
    let n = t.normal.normalize_or(DVec3::Z);
    let x = (t.dir - n * t.dir.dot(n)).normalize_or(ocs_axes(n).0);
    let y = n.cross(x);
    let world = |q: DVec2| t.pos + x * q.x + y * q.y;
    let (ax, ay) = ocs_axes(n);
    let rotation = x.dot(ay).atan2(x.dot(ax));
    let style = TextStyle::default();
    let row_h = h * 2.0;
    let pad = h * 0.5;
    let sym_w = h * 1.1;

    let mut strokes: Vec<Vec<DVec3>> = Vec::new();
    let mut texts: Vec<Text> = Vec::new();
    let mut tris: Vec<[DVec3; 3]> = Vec::new();
    let mut text_strokes: Vec<Vec<DVec3>> = Vec::new();
    let mut max_x: f64 = 0.0;
    let rows = parse(&t.text);
    let mut drawn_rows = 0;
    for row in &rows {
        if row.iter().all(|c| c.is_empty()) {
            continue;
        }
        let top = -(drawn_rows as f64) * row_h + row_h / 2.0;
        let mid = top - row_h / 2.0;
        let mut cx = 0.0;
        for cell in row.iter().filter(|c| !c.is_empty()) {
            let left = cx;
            cx += pad;
            for item in cell {
                match item {
                    Item::Symbol(ch) => {
                        let c = DVec2::new(cx + sym_w / 2.0, mid);
                        strokes.extend(symbol(*ch, c, h).into_iter().map(|s| s.into_iter().map(world).collect()));
                        cx += sym_w;
                    }
                    Item::Text(s) => {
                        let mut txt = Text::new(s.clone(), world(DVec2::new(cx, mid - h / 2.0)), h, &style);
                        txt.rotation = rotation;
                        txt.normal = n;
                        let l = crate::entities::drawing::text::layout(&txt);
                        let along: Vec<f64> = l.corners.iter().map(|p| (*p - t.pos).dot(x)).collect();
                        let w = along.iter().cloned().fold(f64::MIN, f64::max) - along.iter().cloned().fold(f64::MAX, f64::min);
                        text_strokes.extend(l.strokes);
                        tris.extend(l.tris);
                        texts.push(txt);
                        cx += w.max(0.0);
                    }
                }
            }
            cx += pad;
            let box_pts = [DVec2::new(left, top), DVec2::new(cx, top), DVec2::new(cx, top - row_h), DVec2::new(left, top - row_h), DVec2::new(left, top)];
            strokes.push(box_pts.iter().map(|q| world(*q)).collect());
        }
        max_x = max_x.max(cx);
        drawn_rows += 1;
    }
    let bottom = row_h / 2.0 - drawn_rows.max(1) as f64 * row_h;
    let corners = [world(DVec2::new(0.0, bottom)), world(DVec2::new(max_x, bottom)), world(DVec2::new(max_x, row_h / 2.0)), world(DVec2::new(0.0, row_h / 2.0))];
    let frame = strokes.len();
    strokes.extend(text_strokes);
    Layout { strokes, tris, frame, texts, corners }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_the_code() {
        let code = "{\\Fgdt;j}%%v{\\Fgdt;n}0.1{\\Fgdt;m}%%vA%%vB%%v^J{\\Fgdt;r}%%v0.05";
        let rows = parse(code);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], vec![Item::Symbol('j')]);
        assert_eq!(rows[0][1], vec![Item::Symbol('n'), Item::Text("0.1".into()), Item::Symbol('m')]);
        assert_eq!(rows[0][2], vec![Item::Text("A".into())]);
        assert!(rows[0][4].is_empty());
        assert_eq!(encode(&rows), code);
    }

    #[test]
    fn edits_the_first_row_as_typed() {
        let code = "{\\Fgdt;r}%%v1%%v2%%v%%v%%v^J10";
        assert_eq!(first_row(code), (Some('r'), "1".into(), vec![]));
        let new = set_first_row(code, Some('j'), "Ø0.05(M)", &["A".into(), "B(L)".into()]);
        assert_eq!(new, "{\\Fgdt;j}%%v{\\Fgdt;n}0.05{\\Fgdt;m}%%v2%%vA%%vB{\\Fgdt;l}%%v^J10");
        assert_eq!(first_row(&new), (Some('j'), "Ø0.05(M)".into(), vec!["A".into(), "B(L)".into()]));
        assert_eq!(symbol_by_name("pos"), Some('j'));
        assert_eq!(symbol_by_name("평면도"), Some('c'));
    }

    #[test]
    fn lays_out_boxes_per_filled_cell() {
        let t = Tolerance { text: "{\\Fgdt;r}%%v1%%v2%%v%%v%%v^J10".into(), pos: DVec3::new(100.0, 50.0, 0.0), dir: DVec3::X, normal: DVec3::Z, height: 2.5 };
        let l = layout(&t);
        // Three boxes in the first row, one in the second; two concentric circles.
        assert!(l.strokes.iter().filter(|s| s.len() == 5).count() >= 4);
        assert_eq!(l.texts.len(), 3);
        // Left middle of the first row is the insertion point.
        assert!((l.corners[3].y - 52.5).abs() < 1e-9 && (l.corners[0].y - 42.5).abs() < 1e-9, "{:?}", l.corners);
        assert!((l.corners[0].x - 100.0).abs() < 1e-9);
    }
}
