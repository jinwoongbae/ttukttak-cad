//! Dimensions and geometric tolerance frames.

use crate::entities::drawing::model::{DimKind, Geom};
use glam::DVec3;
use crate::entities::session::command::*;

pub struct DimCmd {
    kind: DimKind,
    /// Points given so far (linear: the two origins; angular by points:
    /// vertex, first, second).
    pts: Vec<DVec3>,
    /// Radial: the measured circle (centre, radius).
    circle: Option<(DVec3, f64)>,
    /// Angular: first line picked (its ends, the point picked on it).
    first_line: Option<(DVec3, DVec3, DVec3)>,
    /// Angular: vertex and the two points once known.
    angle: Option<(DVec3, DVec3, DVec3)>,
    /// Angular from a circle: centre, first point.
    circle_point: Option<(DVec3, DVec3)>,
    /// Angular by three points (Enter at the first prompt).
    by_points: bool,
}

/// Where two lines in the working plane cross (as infinite lines).
pub fn line_cross(a0: DVec3, a1: DVec3, b0: DVec3, b1: DVec3, n: DVec3) -> Option<DVec3> {
    let (ox, oy) = crate::entities::drawing::model::ocs_axes(n);
    let f = |p: DVec3| glam::DVec2::new(p.dot(ox), p.dot(oy));
    let (p, r, q, s) = (f(a0), f(a1) - f(a0), f(b0), f(b1) - f(b0));
    let den = r.perp_dot(s);
    if den.abs() < 1e-12 * r.length() * s.length() {
        return None;
    }
    let t = (q - p).perp_dot(s) / den;
    Some(a0 + (a1 - a0) * t)
}

impl DimCmd {
    pub fn new(kind: DimKind) -> Self {
        DimCmd { kind, pts: Vec::new(), circle: None, first_line: None, angle: None, circle_point: None, by_points: false }
    }

    fn make(&self, at: DVec3, ctx: &Ctx) -> Option<Geom> {
        let n = ctx.normal;
        let (ox, oy) = crate::entities::drawing::model::ocs_axes(n);
        let (a, b, c) = match self.kind {
            DimKind::Linear | DimKind::Aligned => (*self.pts.first()?, *self.pts.get(1)?, DVec3::ZERO),
            DimKind::Radius | DimKind::Diameter => {
                let (center, r) = self.circle?;
                let v = at - center;
                let v = v - n * v.dot(n);
                let u = if v.length() > 1e-12 { v.normalize() } else { ox };
                (center, center + u * r, DVec3::ZERO)
            }
            DimKind::Angular => {
                let (c, a, b) = self.angle?;
                (a, b, c)
            }
        };
        // Linear: horizontal or vertical, whichever way the cursor pulled.
        let angle = if self.kind == DimKind::Linear {
            let m = (a + b) * 0.5;
            let d = at - m;
            let (span_x, span_y) = (((b - a).dot(ox)).abs(), ((b - a).dot(oy)).abs());
            let (off_x, off_y) = (d.dot(ox).abs() - span_x / 2.0, d.dot(oy).abs() - span_y / 2.0);
            if off_y >= off_x { 0.0 } else { std::f64::consts::FRAC_PI_2 }
        } else {
            0.0
        };
        let st = ctx.doc.current_text_style();
        let d = crate::entities::drawing::model::Dim {
            kind: self.kind,
            a,
            b,
            c,
            at,
            angle,
            normal: n,
            text: String::new(),
            height: default_text_height(ctx.doc),
            style: st.name,
            font: st.font,
            bigfont: st.bigfont,
        };
        (crate::entities::drawing::dim::measurement(&d) > 1e-9).then(|| Geom::Dim(Box::new(d)))
    }

    /// Everything known: only the location is left to give.
    fn placing(&self) -> bool {
        match self.kind {
            DimKind::Linear | DimKind::Aligned => self.pts.len() >= 2,
            DimKind::Radius | DimKind::Diameter => self.circle.is_some(),
            DimKind::Angular => self.angle.is_some(),
        }
    }
}

impl Command for DimCmd {
    fn name(&self) -> &'static str {
        self.kind.name()
    }
    fn prompt(&self) -> String {
        if self.placing() {
            return match self.kind {
                DimKind::Angular => "치수 호의 위치 지정".into(),
                DimKind::Radius | DimKind::Diameter => "치수선 위치 지정".into(),
                _ => "치수선 위치 지정".into(),
            };
        }
        match self.kind {
            DimKind::Linear | DimKind::Aligned => ["첫 번째 치수보조선 원점 지정", "두 번째 치수보조선 원점 지정"][self.pts.len().min(1)].into(),
            DimKind::Radius | DimKind::Diameter => "원 또는 호 선택".into(),
            DimKind::Angular if self.by_points => ["각도의 꼭짓점 지정", "첫 번째 각도 끝점 지정", "두 번째 각도 끝점 지정"][self.pts.len().min(2)].into(),
            DimKind::Angular if self.circle_point.is_some() => "두 번째 각도 끝점 지정".into(),
            DimKind::Angular if self.first_line.is_some() => "두 번째 선 선택".into(),
            DimKind::Angular => "호, 원 또는 선 선택, 또는 Enter로 꼭짓점 지정".into(),
        }
    }
    fn wants_pick(&self) -> bool {
        !self.placing() && matches!(self.kind, DimKind::Radius | DimKind::Diameter | DimKind::Angular) && !self.by_points && self.circle_point.is_none()
    }
    fn base(&self) -> Option<DVec3> {
        match self.kind {
            DimKind::Linear | DimKind::Aligned => self.pts.last().copied(),
            DimKind::Radius | DimKind::Diameter => self.circle.map(|c| c.0),
            DimKind::Angular => self.angle.map(|a| a.0).or(self.circle_point.map(|c| c.0)).or(self.pts.first().copied()),
        }
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if self.placing() {
            return match inp {
                Input::Point(p) | Input::Pick(_, p) => match self.make(p, ctx) {
                    // One dimension per command, as in AutoCAD.
                    Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                    None => Step::Message("잴 길이나 각도가 0입니다.".into()),
                },
                Input::Enter => Step::Done,
                _ => Step::Continue,
            };
        }
        let n = ctx.normal;
        match (self.kind, inp) {
            (_, Input::Enter) if self.kind == DimKind::Angular && self.first_line.is_none() && !self.by_points && self.circle_point.is_none() => {
                self.by_points = true;
                Step::Continue
            }
            (_, Input::Enter) => Step::Done,
            (DimKind::Linear | DimKind::Aligned, Input::Point(p)) => {
                self.pts.push(p);
                Step::Continue
            }
            (DimKind::Radius | DimKind::Diameter, Input::Pick(Some(i), _)) => match &ctx.doc.entities[i].geom {
                Geom::Circle { center, radius, .. } | Geom::Arc { center, radius, .. } => {
                    self.circle = Some((*center, *radius));
                    Step::Continue
                }
                _ => Step::Message("원이나 호를 선택하세요.".into()),
            },
            (DimKind::Angular, Input::Point(p)) if self.by_points => {
                self.pts.push(p);
                if self.pts.len() == 3 {
                    self.angle = Some((self.pts[0], self.pts[1], self.pts[2]));
                }
                Step::Continue
            }
            (DimKind::Angular, Input::Point(p)) if self.circle_point.is_some() => {
                let (c, a) = self.circle_point.unwrap();
                self.angle = Some((c, a, p));
                Step::Continue
            }
            (DimKind::Angular, Input::Pick(Some(i), at)) => match (&ctx.doc.entities[i].geom, self.first_line) {
                (Geom::Arc { center, radius, start, end, normal }, None) => {
                    let a = crate::entities::drawing::model::point_on_circle(*center, *radius, *normal, *start);
                    let b = crate::entities::drawing::model::point_on_circle(*center, *radius, *normal, *end);
                    // Arcs run counter-clockwise about their own normal.
                    let (a, b) = if normal.dot(n) >= 0.0 { (a, b) } else { (b, a) };
                    self.angle = Some((*center, a, b));
                    Step::Continue
                }
                (Geom::Circle { center, .. }, None) => {
                    self.circle_point = Some((*center, at));
                    Step::Continue
                }
                (Geom::Line(p0, p1), None) => {
                    self.first_line = Some((*p0, *p1, at));
                    Step::Continue
                }
                (Geom::Line(q0, q1), Some((p0, p1, pa))) => match line_cross(p0, p1, *q0, *q1, n) {
                    Some(c) => {
                        // Each ray runs from the corner towards where its line was picked.
                        let far = |e0: DVec3, e1: DVec3, picked: DVec3| {
                            if picked.distance(c) > 1e-9 * (1.0 + c.length()) {
                                picked
                            } else if e0.distance(c) > e1.distance(c) {
                                e0
                            } else {
                                e1
                            }
                        };
                        self.angle = Some((c, far(p0, p1, pa), far(*q0, *q1, at)));
                        self.first_line = None;
                        Step::Continue
                    }
                    None => Step::Message("두 선이 평행합니다.".into()),
                },
                (_, None) => Step::Message("호, 원 또는 선을 선택하세요.".into()),
                _ => Step::Message("선을 선택하세요.".into()),
            },
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if self.placing() {
            return self.make(cursor, ctx).into_iter().collect();
        }
        match (self.kind, self.pts.as_slice()) {
            (DimKind::Linear | DimKind::Aligned, [p]) => vec![line(*p, cursor)],
            (DimKind::Angular, [c, rest @ ..]) => {
                let mut v = vec![line(*c, cursor)];
                v.extend(rest.iter().map(|p| line(*c, *p)));
                v
            }
            _ => match self.circle_point {
                Some((c, a)) => vec![line(c, a), line(c, cursor)],
                None => Vec::new(),
            },
        }
    }
}

/// Places a geometric tolerance frame: symbol, tolerance, datums, point.
#[derive(Default)]
pub struct ToleranceCmd {
    sym: Option<Option<char>>,
    tol: Option<String>,
    datums: Option<Vec<String>>,
}

impl ToleranceCmd {
    fn make(&self, p: DVec3, ctx: &Ctx) -> Option<Geom> {
        let (Some(sym), Some(tol), Some(datums)) = (&self.sym, &self.tol, &self.datums) else { return None };
        let text = crate::entities::drawing::tolerance::set_first_row("", *sym, tol, datums);
        let n = ctx.normal;
        Some(Geom::Tolerance(Box::new(crate::entities::drawing::model::Tolerance { text, pos: p, dir: crate::entities::drawing::model::ocs_axes(n).0, normal: n, height: default_text_height(ctx.doc) })))
    }
}

impl Command for ToleranceCmd {
    fn name(&self) -> &'static str {
        "기하 공차"
    }
    fn prompt(&self) -> String {
        if self.sym.is_none() {
            "기호 (POS 위치도, PER 직각도, PAR 평행도, FLA 평면도, CIR 진원도, CYL 원통도, STR 진직도, CON 동심도, SYM 대칭도, ANG 경사도, PRL·PRS 윤곽도, RUN·TRU 흔들림, Enter = 없음)".into()
        } else if self.tol.is_none() {
            "공차 값 (예: 0.05, Ø0.1(M))".into()
        } else if self.datums.is_none() {
            "데이텀 (예: A B C, Enter = 없음)".into()
        } else {
            "삽입점 지정".into()
        }
    }
    fn wants_text(&self) -> bool {
        self.datums.is_none()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        let typed = match &inp {
            Input::Raw(t) | Input::Text(t) => Some(t.trim().to_string()),
            Input::Enter => Some(String::new()),
            _ => None,
        };
        if self.sym.is_none() {
            let Some(t) = typed else { return Step::Continue };
            if t.is_empty() {
                self.sym = Some(None);
            } else if let Some(c) = crate::entities::drawing::tolerance::symbol_by_name(&t) {
                self.sym = Some(Some(c));
            } else {
                return Step::Message(format!("모르는 기호입니다: {t}"));
            }
            return Step::Continue;
        }
        if self.tol.is_none() {
            let Some(t) = typed else { return Step::Continue };
            if t.is_empty() {
                return Step::Message("공차 값을 입력하세요.".into());
            }
            self.tol = Some(t);
            return Step::Continue;
        }
        if self.datums.is_none() {
            let Some(t) = typed else { return Step::Continue };
            let ds: Vec<String> = t.split_whitespace().map(str::to_string).collect();
            if ds.len() > 3 {
                return Step::Message("데이텀은 3개까지입니다.".into());
            }
            self.datums = Some(ds);
            return Step::Continue;
        }
        match inp {
            Input::Point(p) => match self.make(p, ctx) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Continue,
            },
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        self.make(cursor, ctx).into_iter().collect()
    }
}
