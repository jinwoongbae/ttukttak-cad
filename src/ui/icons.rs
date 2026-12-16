//! Vector toolbar icons, drawn with the egui painter so they stay crisp at
//! any DPI and need no image assets.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Line,
    XLine,
    Polyline,
    Circle,
    Arc,
    Rect,
    Point,
    Text,
    Ellipse,
    Hatch,
    DimLinear,
    DimAligned,
    DimAngular,
    DimRadius,
    DimDiameter,
    Block,
    InsertBlock,
    BlockEdit,
    AttDef,
    Wipeout,
    Image,
    Tolerance,
    Explode,
    Move,
    Copy,
    Rotate,
    Scale,
    Mirror,
    Offset,
    Trim,
    Extend,
    Fillet,
    Chamfer,
    Erase,
    Box,
    Extrude,
    Union,
    Subtract,
    Intersect,
    ViewTop,
    ViewFront,
    ViewRight,
    ViewIso,
    Fit,
    Undo,
    Redo,
    New,
    Open,
    Save,
    Eye,
    EyeOff,
    Plus,
}

/// Paint `icon` inside `r` (designed on a 24x24 grid).
pub fn paint(p: &Painter, r: Rect, icon: Icon, color: Color32) {
    let s = r.width().min(r.height()) / 24.0;
    let o = r.center() - vec2(12.0, 12.0) * s;
    let at = |x: f32, y: f32| o + vec2(x, y) * s;
    let st = Stroke::new(1.6 * s.max(0.75), color);
    let thin = Stroke::new(1.1 * s.max(0.75), color.gamma_multiply(0.7));
    let line = |a: Pos2, b: Pos2| p.line_segment([a, b], st);
    let poly = |pts: &[(f32, f32)], closed: bool, stroke: Stroke| {
        let pts: Vec<Pos2> = pts.iter().map(|(x, y)| at(*x, *y)).collect();
        if closed {
            p.add(Shape::closed_line(pts, stroke));
        } else {
            p.add(Shape::line(pts, stroke));
        }
    };
    let node = |x: f32, y: f32| p.rect_filled(Rect::from_center_size(at(x, y), vec2(3.4, 3.4) * s), 0.5 * s, color);
    let arc = |cx: f32, cy: f32, rad: f32, a0: f32, a1: f32, stroke: Stroke| {
        let n = 24;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = a0 + (a1 - a0) * i as f32 / n as f32;
                at(cx + rad * a.cos(), cy + rad * a.sin())
            })
            .collect();
        p.add(Shape::line(pts, stroke));
    };
    let arrow_head = |tip: Pos2, dir: eframe::egui::Vec2| {
        let d = dir.normalized() * 3.6 * s;
        let n = vec2(-d.y, d.x) * 0.75;
        p.add(Shape::convex_polygon(vec![tip, tip - d + n, tip - d - n], color, Stroke::NONE));
    };
    // Isometric cube outline; `face` 0 top, 1 front-left, 2 front-right to fill.
    let cube = |fill: Option<usize>| {
        let top = [(12.0, 4.0), (20.0, 8.0), (12.0, 12.0), (4.0, 8.0)];
        let left = [(4.0, 8.0), (12.0, 12.0), (12.0, 21.0), (4.0, 17.0)];
        let right = [(12.0, 12.0), (20.0, 8.0), (20.0, 17.0), (12.0, 21.0)];
        if let Some(f) = fill {
            let face = [top, left, right][f];
            p.add(Shape::convex_polygon(face.iter().map(|(x, y)| at(*x, *y)).collect(), color.gamma_multiply(0.45), Stroke::NONE));
        }
        poly(&top, true, st);
        poly(&[(4.0, 8.0), (4.0, 17.0), (12.0, 21.0), (20.0, 17.0), (20.0, 8.0)], false, st);
        line(at(12.0, 12.0), at(12.0, 21.0));
    };

    match icon {
        Icon::Line => {
            line(at(5.0, 19.0), at(19.0, 5.0));
            node(5.0, 19.0);
            node(19.0, 5.0);
        }
        Icon::XLine => {
            // A line through a point, running out past the frame.
            line(at(1.0, 19.0), at(23.0, 5.0));
            for (x, y) in [(1.0, 19.0), (23.0, 5.0)] {
                p.circle_filled(at(x, y), 0.9 * s, color);
            }
            node(12.0, 12.0);
        }
        Icon::Polyline => {
            poly(&[(4.0, 18.0), (9.0, 7.0), (15.0, 15.0), (20.0, 5.0)], false, st);
            for (x, y) in [(4.0, 18.0), (9.0, 7.0), (15.0, 15.0), (20.0, 5.0)] {
                node(x, y);
            }
        }
        Icon::Circle => {
            p.circle_stroke(at(12.0, 12.0), 8.0 * s, st);
            p.circle_filled(at(12.0, 12.0), 1.6 * s, color);
        }
        Icon::Arc => {
            arc(12.0, 15.0, 8.0, PI, TAU, st);
            node(4.0, 15.0);
            node(20.0, 15.0);
            node(12.0, 7.0);
        }
        Icon::Rect => {
            poly(&[(4.0, 6.0), (20.0, 6.0), (20.0, 18.0), (4.0, 18.0)], true, st);
            node(4.0, 6.0);
            node(20.0, 18.0);
        }
        Icon::Point => {
            line(at(12.0, 5.0), at(12.0, 19.0));
            line(at(5.0, 12.0), at(19.0, 12.0));
            p.circle_filled(at(12.0, 12.0), 2.4 * s, color);
        }
        Icon::Text => {
            // A serif "A" with a baseline.
            line(at(5.0, 18.0), at(12.0, 4.5));
            line(at(12.0, 4.5), at(19.0, 18.0));
            line(at(8.0, 13.0), at(16.0, 13.0));
            line(at(3.5, 20.5), at(20.5, 20.5));
        }
        Icon::Ellipse => {
            let pts: Vec<(f32, f32)> = (0..=32).map(|i| {
                let t = i as f32 / 32.0 * TAU;
                (12.0 + 8.5 * t.cos(), 12.0 + 5.0 * t.sin())
            }).collect();
            poly(&pts, true, st);
            node(12.0, 12.0);
        }
        Icon::Hatch => {
            poly(&[(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0)], true, st);
            for k in 0..4 {
                let o = 4.0 + k as f32 * 5.0;
                p.line_segment([at(4.0, o + 4.0), at(o + 4.0, 4.0)], thin);
                p.line_segment([at(o, 20.0), at(20.0, o)], thin);
            }
        }
        Icon::DimLinear => {
            line(at(5.0, 19.0), at(5.0, 7.0));
            line(at(19.0, 19.0), at(19.0, 7.0));
            line(at(5.0, 10.0), at(19.0, 10.0));
            arrow_head(at(5.0, 10.0), vec2(-1.0, 0.0));
            arrow_head(at(19.0, 10.0), vec2(1.0, 0.0));
            p.line_segment([at(9.0, 15.0), at(15.0, 15.0)], thin);
        }
        Icon::DimAligned => {
            line(at(4.0, 18.0), at(8.0, 14.0));
            line(at(14.0, 8.0), at(18.0, 4.0));
            line(at(5.0, 11.0), at(11.0, 5.0));
            arrow_head(at(5.0, 11.0), vec2(-1.0, 1.0));
            arrow_head(at(11.0, 5.0), vec2(1.0, -1.0));
            p.line_segment([at(10.0, 18.0), at(18.0, 10.0)], thin);
        }
        Icon::DimAngular => {
            line(at(4.0, 20.0), at(20.0, 20.0));
            line(at(4.0, 20.0), at(15.0, 6.0));
            arc(4.0, 20.0, 12.0, -0.90, 0.0, st);
            arrow_head(at(16.0, 20.0), vec2(0.0, 1.0));
            arrow_head(at(11.4, 10.6), vec2(-0.8, -0.6));
        }
        Icon::DimRadius => {
            poly(&(0..=32).map(|i| {
                let t = i as f32 / 32.0 * TAU;
                (12.0 + 8.0 * t.cos(), 12.0 + 8.0 * t.sin())
            }).collect::<Vec<_>>(), true, st);
            node(12.0, 12.0);
            line(at(12.0, 12.0), at(17.6, 6.4));
            arrow_head(at(17.6, 6.4), vec2(1.0, -1.0));
        }
        Icon::DimDiameter => {
            poly(&(0..=32).map(|i| {
                let t = i as f32 / 32.0 * TAU;
                (12.0 + 8.0 * t.cos(), 12.0 + 8.0 * t.sin())
            }).collect::<Vec<_>>(), true, st);
            line(at(6.4, 17.6), at(17.6, 6.4));
            arrow_head(at(17.6, 6.4), vec2(1.0, -1.0));
            arrow_head(at(6.4, 17.6), vec2(-1.0, 1.0));
        }
        Icon::Block => {
            poly(&[(4.0, 8.0), (14.0, 8.0), (14.0, 18.0), (4.0, 18.0)], true, st);
            poly(&[(10.0, 4.0), (20.0, 4.0), (20.0, 14.0), (10.0, 14.0)], true, st);
            node(4.0, 18.0);
        }
        Icon::BlockEdit => {
            // A block with a pencil over it.
            poly(&[(3.0, 9.0), (13.0, 9.0), (13.0, 19.0), (3.0, 19.0)], true, st);
            poly(&[(11.0, 17.0), (19.5, 5.5), (22.0, 8.0), (13.5, 19.5)], true, st);
            line(at(11.0, 17.0), at(10.5, 20.5));
            line(at(10.5, 20.5), at(13.5, 19.5));
        }
        Icon::Wipeout => {
            // Lines behind, an empty patch over them.
            line(at(3.0, 5.0), at(21.0, 5.0));
            for y in [11.0, 16.0] {
                line(at(3.0, y), at(6.0, y));
                line(at(18.0, y), at(21.0, y));
            }
            poly(&[(7.0, 8.0), (17.0, 8.0), (17.0, 19.0), (7.0, 19.0)], true, thin);
        }
        Icon::Tolerance => {
            // A feature control frame: position symbol | value | datum.
            poly(&[(2.0, 8.0), (22.0, 8.0), (22.0, 16.0), (2.0, 16.0)], true, st);
            line(at(8.5, 8.0), at(8.5, 16.0));
            line(at(17.0, 8.0), at(17.0, 16.0));
            p.circle_stroke(at(5.25, 12.0), 1.6 * s, thin);
            line(at(3.3, 12.0), at(7.2, 12.0));
            line(at(5.25, 10.0), at(5.25, 14.0));
            line(at(10.5, 12.0), at(15.0, 12.0));
            poly(&[(18.2, 14.5), (19.5, 9.5), (20.8, 14.5)], false, thin);
        }
        Icon::Image => {
            // A picture: frame, sun and hills.
            poly(&[(3.0, 5.0), (21.0, 5.0), (21.0, 19.0), (3.0, 19.0)], true, st);
            p.circle_stroke(at(8.5, 9.5), 1.8 * s, st);
            poly(&[(3.5, 18.0), (9.5, 12.5), (13.0, 15.5), (16.0, 12.0), (20.5, 17.0)], false, st);
        }
        Icon::AttDef => {
            // A tag label with a value line.
            poly(&[(3.0, 7.0), (16.0, 7.0), (21.0, 12.0), (16.0, 17.0), (3.0, 17.0)], true, st);
            p.circle_filled(at(16.0, 12.0), 1.4 * s, color);
            line(at(6.0, 10.5), at(12.0, 10.5));
            line(at(6.0, 13.5), at(10.0, 13.5));
        }
        Icon::InsertBlock => {
            poly(&[(9.0, 9.0), (20.0, 9.0), (20.0, 20.0), (9.0, 20.0)], true, st);
            line(at(3.0, 3.0), at(9.0, 9.0));
            arrow_head(at(9.0, 9.0), vec2(1.0, 1.0));
        }
        Icon::Explode => {
            for (x0, y0, dx, dy) in [(4.0, 4.0, -1.0, -1.0), (14.0, 4.0, 1.0, -1.0), (4.0, 14.0, -1.0, 1.0), (14.0, 14.0, 1.0, 1.0)] {
                let (x, y) = (x0 + dx, y0 + dy);
                poly(&[(x, y), (x + 6.0, y), (x + 6.0, y + 6.0), (x, y + 6.0)], true, st);
            }
        }
        Icon::Move => {
            line(at(12.0, 3.5), at(12.0, 20.5));
            line(at(3.5, 12.0), at(20.5, 12.0));
            arrow_head(at(12.0, 2.5), vec2(0.0, -1.0));
            arrow_head(at(12.0, 21.5), vec2(0.0, 1.0));
            arrow_head(at(2.5, 12.0), vec2(-1.0, 0.0));
            arrow_head(at(21.5, 12.0), vec2(1.0, 0.0));
        }
        Icon::Copy => {
            poly(&[(4.0, 8.0), (15.0, 8.0), (15.0, 20.0), (4.0, 20.0)], true, thin);
            poly(&[(9.0, 4.0), (20.0, 4.0), (20.0, 16.0), (9.0, 16.0)], true, st);
        }
        Icon::Rotate => {
            arc(12.0, 12.0, 7.5, -FRAC_PI_2 + 0.5, PI * 1.5 - 0.1, st);
            let a = PI * 1.5 - 0.1;
            arrow_head(at(12.0 + 7.5 * a.cos(), 12.0 + 7.5 * a.sin()) + vec2(1.5, 0.0) * s, vec2(1.0, 0.25));
            p.circle_filled(at(12.0, 12.0), 1.6 * s, color);
        }
        Icon::Scale => {
            poly(&[(4.0, 4.0), (20.0, 4.0), (20.0, 20.0), (4.0, 20.0)], true, thin);
            poly(&[(4.0, 13.0), (11.0, 13.0), (11.0, 20.0), (4.0, 20.0)], true, st);
            line(at(11.0, 13.0), at(18.0, 6.0));
            arrow_head(at(19.0, 5.0), vec2(1.0, -1.0));
        }
        Icon::Mirror => {
            for k in 0..5 {
                let y = 3.0 + k as f32 * 4.0;
                p.line_segment([at(12.0, y), at(12.0, y + 2.2)], thin);
            }
            poly(&[(9.5, 6.0), (9.5, 18.0), (3.5, 18.0)], true, st);
            poly(&[(14.5, 6.0), (14.5, 18.0), (20.5, 18.0)], true, thin);
        }
        Icon::Offset => {
            arc(12.0, 20.0, 7.0, PI, TAU, thin);
            arc(12.0, 20.0, 12.0, PI + 0.05, TAU - 0.05, st);
            line(at(12.0, 13.0), at(12.0, 8.0));
        }
        Icon::Trim => {
            // A cutting edge; the line beyond it is dashed (removed).
            line(at(14.0, 3.5), at(14.0, 20.5));
            line(at(3.5, 12.0), at(14.0, 12.0));
            for k in 0..2 {
                let x = 16.0 + k as f32 * 3.0;
                p.line_segment([at(x, 12.0), at(x + 1.6, 12.0)], thin);
            }
            // Scissors hint.
            p.circle_stroke(at(6.0, 18.0), 1.8 * s, thin);
            p.line_segment([at(7.4, 16.8), at(11.0, 14.0)], thin);
        }
        Icon::Extend => {
            line(at(19.0, 3.5), at(19.0, 20.5));
            line(at(3.5, 12.0), at(10.0, 12.0));
            for k in 0..2 {
                let x = 11.5 + k as f32 * 3.0;
                p.line_segment([at(x, 12.0), at(x + 1.6, 12.0)], thin);
            }
            arrow_head(at(19.0, 12.0), vec2(1.0, 0.0));
        }
        Icon::Fillet => {
            poly(&[(4.0, 4.0), (4.0, 12.0)], false, st);
            arc(12.0, 12.0, 8.0, PI / 2.0, PI, st);
            poly(&[(12.0, 20.0), (20.0, 20.0)], false, st);
            poly(&[(4.0, 12.0), (4.0, 20.0), (12.0, 20.0)], false, thin);
        }
        Icon::Chamfer => {
            poly(&[(4.0, 4.0), (4.0, 13.0), (11.0, 20.0), (20.0, 20.0)], false, st);
            poly(&[(4.0, 13.0), (4.0, 20.0), (11.0, 20.0)], false, thin);
        }
        Icon::Erase => {
            let pts = [(9.0, 20.0), (3.5, 14.5), (13.0, 5.0), (20.5, 12.5), (13.0, 20.0)];
            poly(&pts, true, st);
            line(at(8.0, 10.0), at(15.5, 17.5));
            line(at(9.0, 20.0), at(20.0, 20.0));
        }
        Icon::Box => cube(Some(2)),
        Icon::Extrude => {
            poly(&[(4.0, 16.0), (12.0, 20.0), (20.0, 16.0), (12.0, 12.0)], true, st);
            poly(&[(4.0, 8.0), (12.0, 12.0), (20.0, 8.0), (12.0, 4.0)], true, thin);
            for (x, y) in [(4.0, 8.0), (20.0, 8.0)] {
                p.line_segment([at(x, y), at(x, y + 8.0)], thin);
            }
            line(at(12.0, 15.5), at(12.0, 7.0));
            arrow_head(at(12.0, 5.5), vec2(0.0, -1.0));
        }
        Icon::Union | Icon::Subtract | Icon::Intersect => {
            // Two overlapping discs; what the operation keeps is filled.
            let (a, b, r) = (pos2(9.0, 12.0), pos2(15.0, 12.0), 6.0f32);
            let soft = color.gamma_multiply(0.45);
            let disc = |c: Pos2| -> Vec<Pos2> { (0..40).map(|i| { let t = TAU * i as f32 / 40.0; at(c.x + r * t.cos(), c.y + r * t.sin()) }).collect() };
            // The lens where they overlap: x = 12, half height sqrt(r² - 9).
            let hh = (r * r - 9.0).sqrt();
            let half = (hh / r).asin();
            let lens: Vec<Pos2> = (0..=16)
                .map(|i| { let t = -half + 2.0 * half * i as f32 / 16.0; at(a.x + r * t.cos(), a.y + r * t.sin()) })
                .chain((0..=16).map(|i| { let t = PI - half + 2.0 * half * i as f32 / 16.0; at(b.x + r * t.cos(), b.y + r * t.sin()) }))
                .collect();
            match icon {
                Icon::Union => {
                    p.add(Shape::convex_polygon(disc(a), soft, Stroke::NONE));
                    p.add(Shape::convex_polygon(disc(b), soft, Stroke::NONE));
                    arc(a.x, a.y, r, half, TAU - half, st);
                    arc(b.x, b.y, r, PI + half, PI + TAU - half, st);
                }
                Icon::Subtract => {
                    // The left disc with the right one's bite taken out.
                    arc(a.x, a.y, r, half, TAU - half, st);
                    arc(b.x, b.y, r, PI - half, PI + half, st);
                    arc(b.x, b.y, r, PI + half, PI + TAU - half, thin);
                }
                _ => {
                    p.add(Shape::convex_polygon(lens, soft, Stroke::NONE));
                    arc(a.x, a.y, r, -half, half, st);
                    arc(b.x, b.y, r, PI - half, PI + half, st);
                    p.circle_stroke(at(a.x, a.y), r * s, thin);
                    p.circle_stroke(at(b.x, b.y), r * s, thin);
                }
            }
        }
        Icon::ViewTop => cube(Some(0)),
        Icon::ViewFront => cube(Some(1)),
        Icon::ViewRight => cube(Some(2)),
        Icon::ViewIso => {
            cube(None);
            p.circle_filled(at(12.0, 12.0), 1.8 * s, color);
        }
        Icon::Fit => {
            for (cx, cy, dx, dy) in [(4.0, 4.0, 1.0, 1.0), (20.0, 4.0, -1.0, 1.0), (4.0, 20.0, 1.0, -1.0), (20.0, 20.0, -1.0, -1.0)] {
                poly(&[(cx + 5.0 * dx, cy), (cx, cy), (cx, cy + 5.0 * dy)], false, st);
            }
            p.rect_stroke(Rect::from_min_max(at(9.0, 9.0), at(15.0, 15.0)), 1.0 * s, thin, eframe::egui::StrokeKind::Middle);
        }
        Icon::Undo | Icon::Redo => {
            let flip = if icon == Icon::Redo { -1.0 } else { 1.0 };
            let fx = |x: f32| if flip < 0.0 { 24.0 - x } else { x };
            let n = 20;
            let pts: Vec<Pos2> = (0..=n)
                .map(|i| {
                    let a = -FRAC_PI_2 + PI * i as f32 / n as f32;
                    at(fx(12.0 + 6.5 * a.cos()), 12.5 + 6.5 * a.sin())
                })
                .collect();
            p.add(Shape::line(pts, st));
            line(at(fx(12.0), 6.0), at(fx(7.0), 6.0));
            line(at(fx(12.0), 19.0), at(fx(6.0), 19.0));
            arrow_head(at(fx(4.5), 6.0), vec2(-flip, 0.0));
        }
        Icon::New => {
            poly(&[(6.0, 3.0), (14.0, 3.0), (19.0, 8.0), (19.0, 21.0), (6.0, 21.0)], true, st);
            poly(&[(14.0, 3.0), (14.0, 8.0), (19.0, 8.0)], false, thin);
        }
        Icon::Open => {
            poly(&[(3.0, 6.0), (9.0, 6.0), (11.0, 8.0), (20.0, 8.0), (20.0, 19.0), (3.0, 19.0)], true, st);
            line(at(3.0, 11.0), at(20.0, 11.0));
        }
        Icon::Save => {
            poly(&[(4.0, 4.0), (17.0, 4.0), (20.0, 7.0), (20.0, 20.0), (4.0, 20.0)], true, st);
            poly(&[(8.0, 4.0), (8.0, 9.0), (15.0, 9.0), (15.0, 4.0)], false, thin);
            p.rect_stroke(Rect::from_min_max(at(7.5, 13.0), at(16.5, 20.0)), 0.0, thin, eframe::egui::StrokeKind::Middle);
        }
        Icon::Eye | Icon::EyeOff => {
            let upper: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let t = i as f32 / 16.0;
                    pos2(3.0 + 18.0 * t, 12.0 - 6.0 * (t * PI).sin())
                })
                .map(|q| at(q.x, q.y))
                .collect();
            let lower: Vec<Pos2> = upper.iter().map(|q| pos2(q.x, at(0.0, 24.0).y - (q.y - o.y))).collect();
            p.add(Shape::line(upper, st));
            p.add(Shape::line(lower, st));
            p.circle_stroke(at(12.0, 12.0), 2.8 * s, st);
            if icon == Icon::EyeOff {
                line(at(4.0, 20.0), at(20.0, 4.0));
            }
        }
        Icon::Plus => {
            line(at(12.0, 5.0), at(12.0, 19.0));
            line(at(5.0, 12.0), at(19.0, 12.0));
        }
    }
}
