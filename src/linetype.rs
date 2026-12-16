//! Linetypes: dashed, dotted and chain lines.
//!
//! A pattern repeats along the whole of a line, arc or polyline, in
//! drawing units times the linetype scale (the drawing's times the
//! entity's), so it keeps its size when zooming, as on paper.

use crate::doc::Linetype;
use glam::DVec3;

/// Linetypes offered in every drawing, sized for millimetre drawings.
pub fn standard() -> Vec<Linetype> {
    let lt = |name: &str, desc: &str, dashes: &[f64]| Linetype { name: name.into(), desc: desc.into(), dashes: dashes.to_vec() };
    vec![
        lt("DASHED", "파선 __ __ __", &[12.0, -6.0]),
        lt("HIDDEN", "숨은선 _ _ _ _", &[6.0, -3.0]),
        lt("CENTER", "중심선 ____ _ ____", &[32.0, -6.0, 6.0, -6.0]),
        lt("DASHDOT", "일점쇄선 __ . __ .", &[12.0, -6.0, 0.0, -6.0]),
        lt("PHANTOM", "이점쇄선 ____ _ _ ____", &[32.0, -6.0, 6.0, -6.0, 6.0, -6.0]),
        lt("DOT", "점선 . . . .", &[0.0, -6.0]),
    ]
}

/// Whether a choice means "no pattern".
pub fn is_continuous(name: &str) -> bool {
    name.is_empty() || name.eq_ignore_ascii_case("CONTINUOUS")
}

/// More dashes than this on one entity and it draws solid, as the
/// pattern would only read as a solid line anyway.
const MAX_DASHES: f64 = 20_000.0;

/// Cuts `strip` into the dashes of `pattern` at `scale`, appending them to
/// `out`. Returns false (appending nothing) when the pattern cannot show:
/// no length, or far too fine for the line.
pub fn dash(strip: &[DVec3], pattern: &[f64], scale: f64, out: &mut Vec<Vec<DVec3>>) -> bool {
    let period: f64 = pattern.iter().map(|d| d.abs()).sum::<f64>() * scale;
    let total: f64 = strip.windows(2).map(|w| w[0].distance(w[1])).sum();
    if period.is_nan() || period <= 0.0 || !period.is_finite() || total <= 0.0 || total / period * pattern.len() as f64 > MAX_DASHES {
        return false;
    }
    // A line shorter than one pattern is drawn solid, as AutoCAD does.
    if total < period {
        out.push(strip.to_vec());
        return true;
    }
    let dot = period * 1e-3;
    let mut k = 0; // pattern element
    let mut left = pattern[0].abs() * scale; // of the current element
    let mut cur: Vec<DVec3> = Vec::new();
    let on = |k: usize| pattern[k] >= 0.0;
    if on(0) {
        cur.push(strip[0]);
    }
    for w in strip.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = a.distance(b);
        if len <= 0.0 {
            continue;
        }
        let dir = (b - a) / len;
        let mut t = 0.0;
        while len - t > left {
            t += left;
            let p = a + dir * t;
            if on(k) {
                if pattern[k] == 0.0 {
                    // A dot: a speck the renderer can draw.
                    cur = vec![p, p + dir * dot];
                } else {
                    cur.push(p);
                }
                out.push(std::mem::take(&mut cur));
            }
            k = (k + 1) % pattern.len();
            left = pattern[k].abs() * scale;
            if on(k) && pattern[k] != 0.0 {
                cur.push(p);
            }
        }
        left -= len - t;
        if on(k) && pattern[k] != 0.0 {
            cur.push(b);
        }
    }
    if cur.len() >= 2 {
        out.push(cur);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_a_line_and_carries_over_corners() {
        let mut out = Vec::new();
        assert!(dash(&[DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0)], &[2.0, -1.0], 1.0, &mut out));
        // 0-2, 3-5, 6-8, 9-10
        assert_eq!(out.len(), 4);
        assert!((out[1][0].x - 3.0).abs() < 1e-12 && (out[1][1].x - 5.0).abs() < 1e-12);
        assert!((out[3][1].x - 10.0).abs() < 1e-12);

        // A dash running round a corner stays one piece.
        let mut out = Vec::new();
        let l = [DVec3::ZERO, DVec3::new(1.0, 0.0, 0.0), DVec3::new(1.0, 5.0, 0.0)];
        dash(&l, &[2.0, -1.0], 1.0, &mut out);
        assert_eq!(out[0].len(), 3);
        assert!((out[0][2] - DVec3::new(1.0, 1.0, 0.0)).length() < 1e-12);
    }

    #[test]
    fn dots_and_limits() {
        let mut out = Vec::new();
        dash(&[DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0)], &[0.0, -2.0], 1.0, &mut out);
        assert_eq!(out.len(), 5);
        assert!(out.iter().all(|d| d[0].distance(d[1]) < 0.01));
        // Too fine: drawn solid by the caller.
        assert!(!dash(&[DVec3::ZERO, DVec3::new(1e6, 0.0, 0.0)], &[1.0, -1.0], 1e-3, &mut Vec::new()));
        // Shorter than one pattern: solid.
        let mut out = Vec::new();
        dash(&[DVec3::ZERO, DVec3::new(1.0, 0.0, 0.0)], &[2.0, -1.0], 1.0, &mut out);
        assert_eq!(out, vec![vec![DVec3::ZERO, DVec3::new(1.0, 0.0, 0.0)]]);
    }
}
