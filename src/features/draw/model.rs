//! Drawing: lines, construction lines, polylines, circles, arcs, rectangles, points, ellipses.

use crate::entities::drawing::model::Geom;
use crate::entities::drawing::geom;
use glam::DVec3;
use crate::entities::session::command::*;

#[derive(Default)]
pub struct LineCmd {
    pts: Vec<DVec3>,
}

impl Command for LineCmd {
    fn name(&self) -> &'static str {
        "선"
    }
    fn prompt(&self) -> String {
        match self.pts.len() {
            0 => "첫 번째 점 지정:".into(),
            1 | 2 => "다음 점 지정 또는 [명령 취소: Esc]:".into(),
            _ => "다음 점 지정 또는 [닫기(C)]:".into(),
        }
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                self.pts.push(p);
                let n = self.pts.len();
                if n >= 2 {
                    return Step::Commit(vec![Op::Add(ctx.new_entity(line(self.pts[n - 2], p)))], true);
                }
                Step::Continue
            }
            Input::Text(t) if t == "C" && self.pts.len() >= 3 => {
                Step::Commit(vec![Op::Add(ctx.new_entity(line(*self.pts.last().unwrap(), self.pts[0])))], false)
            }
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하거나 Enter로 끝내세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        self.pts.last().map(|p| vec![line(*p, c)]).unwrap_or_default()
    }
}

/// Construction lines through a base point, or rays from it.
#[derive(Default)]
pub struct XLineCmd {
    ray: bool,
    base: Option<DVec3>,
    /// Fixed direction (horizontal / vertical) instead of a through point.
    fixed: Option<DVec3>,
}

impl XLineCmd {
    /// A construction line, or with `ray` a ray (one way only).
    pub fn new(ray: bool) -> Self {
        XLineCmd { ray, ..Default::default() }
    }

    fn make(&self, p: DVec3) -> Option<Geom> {
        let (base, dir) = match (self.fixed, self.base) {
            (Some(d), _) => (p, d),
            (None, Some(b)) => (b, (p - b).normalize_or_zero()),
            (None, None) => return None,
        };
        (dir != DVec3::ZERO).then_some(Geom::XLine { base, dir, ray: self.ray })
    }
}

impl Command for XLineCmd {
    fn name(&self) -> &'static str {
        if self.ray { "광선" } else { "구성선" }
    }
    fn prompt(&self) -> String {
        match (self.fixed, self.base, self.ray) {
            (Some(_), ..) => "통과점 지정 <Enter: 끝>:".into(),
            (None, None, false) => "점 지정 또는 [수평(H)/수직(V)]:".into(),
            (None, None, true) => "시작점 지정:".into(),
            (None, Some(_), _) => "통과점 지정 <Enter: 끝>:".into(),
        }
    }
    fn base(&self) -> Option<DVec3> {
        if self.fixed.is_some() { None } else { self.base }
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                if self.fixed.is_none() && self.base.is_none() {
                    self.base = Some(p);
                    return Step::Continue;
                }
                match self.make(p) {
                    Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], true),
                    None => Step::Message("기준점과 다른 점을 지정하세요.".into()),
                }
            }
            Input::Text(t) if !self.ray && self.base.is_none() && (t == "H" || t == "V") => {
                let (ax, ay) = crate::entities::drawing::model::ocs_axes(ctx.normal);
                self.fixed = Some(if t == "H" { ax } else { ay });
                Step::Continue
            }
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하거나 Enter로 끝내세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        self.make(c).into_iter().collect()
    }
}

#[derive(Default)]
pub struct PlineCmd {
    pts: Vec<DVec3>,
}

impl Command for PlineCmd {
    fn name(&self) -> &'static str {
        "폴리선"
    }
    fn prompt(&self) -> String {
        if self.pts.is_empty() { "시작점 지정:".into() } else { "다음 점 지정 또는 [닫기(C)] <Enter: 끝>:".into() }
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                self.pts.push(p);
                Step::Continue
            }
            Input::Text(t) if t == "C" && self.pts.len() >= 3 => {
                Step::Commit(vec![Op::Add(ctx.new_entity(poly(&self.pts, ctx.normal, true)))], false)
            }
            Input::Enter if self.pts.len() >= 2 => Step::Commit(vec![Op::Add(ctx.new_entity(poly(&self.pts, ctx.normal, false)))], false),
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if self.pts.is_empty() {
            return Vec::new();
        }
        let mut p = self.pts.clone();
        p.push(c);
        vec![poly(&p, ctx.normal, false)]
    }
}

#[derive(Default)]
pub struct CircleCmd {
    center: Option<DVec3>,
}

impl Command for CircleCmd {
    fn name(&self) -> &'static str {
        "원"
    }
    fn prompt(&self) -> String {
        if self.center.is_none() { "원의 중심점 지정:".into() } else { "반지름 지정:".into() }
    }
    fn wants_number(&self) -> bool {
        self.center.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        self.center
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        let r = match (self.center, inp) {
            (None, Input::Point(p)) => {
                self.center = Some(p);
                return Step::Continue;
            }
            (Some(c), Input::Point(p)) => c.distance(p),
            (Some(_), Input::Number(r)) => r,
            (_, Input::Enter) => return Step::Done,
            _ => return Step::Message("값이 올바르지 않습니다.".into()),
        };
        if r <= 0.0 {
            return Step::Message("반지름은 0보다 커야 합니다.".into());
        }
        let geom = Geom::Circle { center: self.center.unwrap(), radius: r, normal: ctx.normal };
        Step::Commit(vec![Op::Add(ctx.new_entity(geom))], false)
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match self.center {
            Some(o) if o.distance(c) > 0.0 => {
                vec![Geom::Circle { center: o, radius: o.distance(c), normal: ctx.normal }, line(o, c)]
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct ArcCmd {
    pts: Vec<DVec3>,
}

impl Command for ArcCmd {
    fn name(&self) -> &'static str {
        "호"
    }
    fn prompt(&self) -> String {
        ["호의 시작점 지정:", "호의 두 번째 점 지정:", "호의 끝점 지정:"][self.pts.len().min(2)].into()
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) if self.pts.len() < 2 => {
                self.pts.push(p);
                Step::Continue
            }
            Input::Point(p) => match geom::arc_3p(self.pts[0], self.pts[1], p, ctx.normal) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Message("세 점이 한 직선 위에 있습니다.".into()),
            },
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match self.pts.len() {
            1 => vec![line(self.pts[0], c)],
            2 => geom::arc_3p(self.pts[0], self.pts[1], c, ctx.normal).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct RectCmd {
    first: Option<DVec3>,
}

impl Command for RectCmd {
    fn name(&self) -> &'static str {
        "사각형"
    }
    fn prompt(&self) -> String {
        if self.first.is_none() { "첫 번째 구석점 지정:".into() } else { "다른 구석점 지정 (@가로,세로):".into() }
    }
    fn base(&self) -> Option<DVec3> {
        self.first
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.first, inp) {
            (None, Input::Point(p)) => {
                self.first = Some(p);
                Step::Continue
            }
            (Some(a), Input::Point(b)) => {
                let c = geom::rect_corners(a, b, ctx.normal);
                if c[0].distance(c[2]) < 1e-12 {
                    return Step::Message("크기가 0입니다.".into());
                }
                Step::Commit(vec![Op::Add(ctx.new_entity(poly(&c, ctx.normal, true)))], false)
            }
            (_, Input::Enter) => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        self.first.map(|a| vec![poly(&geom::rect_corners(a, c, ctx.normal), ctx.normal, true)]).unwrap_or_default()
    }
}

pub struct PointCmd;

impl Command for PointCmd {
    fn name(&self) -> &'static str {
        "점"
    }
    fn prompt(&self) -> String {
        "점 지정 <Enter: 끝>:".into()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Point(p)))], true),
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
}

#[derive(Default)]
pub struct EllipseCmd {
    center: Option<DVec3>,
    axis: Option<DVec3>,
}

impl EllipseCmd {
    fn make(&self, minor: f64, ctx: &Ctx) -> Option<Geom> {
        let (c, a) = (self.center?, self.axis?);
        let major = a - c;
        let len = major.length();
        if len < 1e-12 || minor <= 1e-12 {
            return None;
        }
        // Keep the longer axis as the major one, as DXF requires.
        let n = ctx.normal;
        let (major, ratio) = if minor <= len { (major, minor / len) } else { (n.cross(major).normalize() * minor, len / minor) };
        Some(Geom::Ellipse(Box::new(crate::entities::drawing::model::Ellipse { center: c, major, ratio, start: 0.0, end: std::f64::consts::TAU, normal: n })))
    }

    fn minor_from(&self, p: DVec3) -> f64 {
        let (c, a) = (self.center.unwrap(), self.axis.unwrap());
        let d = (a - c).normalize_or_zero();
        let v = p - c;
        (v - d * v.dot(d)).length()
    }
}

impl Command for EllipseCmd {
    fn name(&self) -> &'static str {
        "타원"
    }
    fn prompt(&self) -> String {
        match (self.center, self.axis) {
            (None, _) => "타원의 중심 지정".into(),
            (_, None) => "축의 끝점 지정".into(),
            _ => "다른 축의 거리 지정".into(),
        }
    }
    fn wants_number(&self) -> bool {
        self.axis.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        self.center
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.center, self.axis, inp) {
            (None, _, Input::Point(p)) => {
                self.center = Some(p);
                Step::Continue
            }
            (Some(c), None, Input::Point(p)) if p.distance(c) > 1e-12 => {
                self.axis = Some(p);
                Step::Continue
            }
            (Some(_), Some(_), Input::Point(p)) => match self.make(self.minor_from(p), ctx) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Message("길이가 0인 축은 만들 수 없습니다.".into()),
            },
            (Some(_), Some(_), Input::Number(v)) => match self.make(v, ctx) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Message("양수 거리를 입력하세요.".into()),
            },
            (_, _, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match (self.center, self.axis) {
            (Some(c), None) => vec![line(c, cursor)],
            (Some(_), Some(_)) => self.make(self.minor_from(cursor), ctx).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}
