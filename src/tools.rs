//! Drawing and editing commands, each a small state machine fed with
//! points, numbers and keywords by the session.

use crate::doc::{DimKind, Document, EntColor, Entity, Geom, PolyVertex};
use crate::geom;
use crate::solid;
use glam::{DMat4, DVec3};

pub enum Input {
    Point(DVec3),
    Number(f64),
    /// A keyword option, upper-cased.
    Text(String),
    Enter,
    /// An object picked by clicking, and the point on it nearest the click.
    Pick(Option<usize>, DVec3),
    /// Free text, exactly as typed (text content).
    Raw(String),
}

pub enum Op {
    Add(Entity),
    /// A new block definition.
    AddBlock(std::sync::Arc<crate::doc::Block>),
    Set(usize, Geom),
    Delete(Vec<usize>),
}

pub enum Step {
    Continue,
    /// Apply these edits; `true` keeps the command running.
    Commit(Vec<Op>, bool),
    Done,
    /// Keep running, but tell the user something.
    Message(String),
    /// Open this block in the block editor.
    EditBlock(String),
    /// Leave the block editor, keeping the changes or not.
    CloseBlock(bool),
    /// The block being edited gets this base point.
    SetBase(DVec3),
    /// Select objects again (a second set), then `selected` once more.
    SelectMore,
    /// Stop, telling the user why.
    Fail(String),
}

pub struct Ctx<'a> {
    pub doc: &'a Document,
    /// Working plane normal.
    pub normal: DVec3,
    /// Entity under the cursor, for commands that pick objects.
    pub hover: Option<usize>,
}

impl Ctx<'_> {
    fn new_entity(&self, geom: Geom) -> Entity {
        Entity::new(self.doc.current_layer, EntColor::ByLayer, geom)
    }
}

pub trait Command {
    fn name(&self) -> &'static str;
    fn prompt(&self) -> String;
    /// Needs a selection set before it starts taking input.
    fn needs_selection(&self) -> bool {
        false
    }
    /// Called once the selection is confirmed.
    fn selected(&mut self, _sel: Vec<usize>, _ctx: &Ctx) -> Step {
        Step::Continue
    }
    /// What to say while objects are being selected, if not the usual.
    fn select_prompt(&self) -> Option<String> {
        None
    }
    /// Bare numbers typed now are values (radius, angle…), not distances.
    fn wants_number(&self) -> bool {
        false
    }
    /// The command line is taking free text: spaces are part of it.
    fn wants_text(&self) -> bool {
        false
    }
    /// The next click picks an object rather than a point.
    fn wants_pick(&self) -> bool {
        false
    }
    /// Point the rubber band, ortho and direct distance work from.
    fn base(&self) -> Option<DVec3> {
        None
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step;
    /// Temporary geometry showing what the next input would do.
    fn preview(&self, _cursor: DVec3, _ctx: &Ctx) -> Vec<Geom> {
        Vec::new()
    }
    /// Entity indices the command is working on (highlighted).
    fn working_set(&self) -> &[usize] {
        &[]
    }
}

/// Look up a command by name or alias (English or Korean).
pub fn by_name(name: &str) -> Option<Box<dyn Command>> {
    let n = name.trim().to_uppercase();
    Some(match n.as_str() {
        "L" | "LINE" | "선" => Box::new(LineCmd::default()),
        "XL" | "XLINE" | "구성선" => Box::new(XLineCmd { ray: false, ..Default::default() }),
        "RAY" | "광선" => Box::new(XLineCmd { ray: true, ..Default::default() }),
        "PL" | "PLINE" | "폴리선" => Box::new(PlineCmd::default()),
        "C" | "CIRCLE" | "원" => Box::new(CircleCmd::default()),
        "A" | "ARC" | "호" => Box::new(ArcCmd::default()),
        "REC" | "RECTANG" | "RECTANGLE" | "사각형" => Box::new(RectCmd::default()),
        "MV" | "MVIEW" | "뷰포트" => Box::new(MviewCmd::default()),
        "PO" | "POINT" | "점" => Box::new(PointCmd),
        "M" | "MOVE" | "이동" => Box::new(XformCmd::new(Xform::Move)),
        "CO" | "CP" | "COPY" | "복사" => Box::new(XformCmd::new(Xform::Copy)),
        "RO" | "ROTATE" | "회전" => Box::new(XformCmd::new(Xform::Rotate)),
        "SC" | "SCALE" | "축척" => Box::new(XformCmd::new(Xform::Scale)),
        "MI" | "MIRROR" | "대칭" => Box::new(XformCmd::new(Xform::Mirror)),
        "O" | "OFFSET" | "간격띄우기" => Box::new(OffsetCmd::default()),
        "E" | "ERASE" | "지우기" | "삭제" => Box::new(EraseCmd),
        "BOX" | "상자" => Box::new(BoxCmd::default()),
        "EXT" | "EXTRUDE" | "돌출" => Box::new(ExtrudeCmd::default()),
        "UNI" | "UNION" | "합집합" | "합치기" => Box::new(BoolCmd::new(solid::Op::Union)),
        "SU" | "SUBTRACT" | "차집합" | "빼기" => Box::new(BoolCmd::new(solid::Op::Subtract)),
        "IN" | "INTERSECT" | "교집합" => Box::new(BoolCmd::new(solid::Op::Intersect)),
        "EL" | "ELLIPSE" | "타원" => Box::new(EllipseCmd::default()),
        "H" | "BH" | "HATCH" | "BHATCH" | "해치" => Box::new(HatchCmd::default()),
        "DLI" | "DIMLINEAR" | "치수" | "선형치수" => Box::new(DimCmd::new(DimKind::Linear)),
        "DAL" | "DIMALIGNED" | "정렬치수" => Box::new(DimCmd::new(DimKind::Aligned)),
        "DRA" | "DIMRADIUS" | "반지름치수" => Box::new(DimCmd::new(DimKind::Radius)),
        "DDI" | "DIMDIAMETER" | "지름치수" => Box::new(DimCmd::new(DimKind::Diameter)),
        "DAN" | "DIMANGULAR" | "각도치수" => Box::new(DimCmd::new(DimKind::Angular)),
        "B" | "BLOCK" | "블록" => Box::new(BlockCmd::default()),
        "ATT" | "ATTDEF" | "속성정의" | "속성" => Box::new(AttDefCmd::default()),
        "WIPEOUT" | "WO" | "가림" | "가림영역" => Box::new(WipeoutCmd::default()),
        "TOL" | "TOLERANCE" | "공차" | "기하공차" => Box::new(ToleranceCmd::default()),
        "BASE" | "기준점" => Box::new(BaseCmd),
        "IMAGE" | "IMAGEATTACH" | "IAT" | "IM" | "이미지" => Box::new(ImageCmd::default()),
        "I" | "INSERT" | "삽입" => Box::new(InsertCmd::default()),
        "X" | "EXPLODE" | "분해" => Box::new(ExplodeCmd),
        "BE" | "BEDIT" | "블록편집" => Box::new(BEditCmd),
        "BC" | "BCLOSE" | "블록닫기" => Box::new(BCloseCmd),
        "TR" | "TRIM" | "자르기" => Box::new(TrimCmd { extend: false }),
        "EX" | "EXTEND" | "연장" => Box::new(TrimCmd { extend: true }),
        "F" | "FILLET" | "모깎기" => Box::new(CornerCmd::new(false)),
        "CHA" | "CHAMFER" | "모따기" => Box::new(CornerCmd::new(true)),
        "DT" | "TEXT" | "DTEXT" | "T" | "MT" | "MTEXT" | "문자" | "글자" => Box::new(TextCmd::default()),
        _ => return None,
    })
}

fn line(a: DVec3, b: DVec3) -> Geom {
    Geom::Line(a, b)
}

fn poly(pts: &[DVec3], normal: DVec3, closed: bool) -> Geom {
    Geom::Polyline { verts: pts.iter().map(|p| PolyVertex { pos: *p, bulge: 0.0 }).collect(), normal, closed }
}

// ---------------------------------------------------------------------------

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
                let (ax, ay) = crate::doc::ocs_axes(ctx.normal);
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

/// A window onto the model, drawn on a sheet: two corners, the whole
/// model fitted in it.
#[derive(Default)]
pub struct MviewCmd {
    first: Option<DVec3>,
}

impl Command for MviewCmd {
    fn name(&self) -> &'static str {
        "뷰포트"
    }
    fn prompt(&self) -> String {
        if self.first.is_none() { "뷰포트의 첫 번째 구석점 지정:".into() } else { "다른 구석점 지정:".into() }
    }
    fn base(&self) -> Option<DVec3> {
        self.first
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if ctx.doc.space.is_none() {
            return Step::Fail("뷰포트는 배치에서 만듭니다. 아래쪽 배치 탭을 누르세요.".into());
        }
        match (self.first, inp) {
            (None, Input::Point(p)) => {
                self.first = Some(p);
                Step::Continue
            }
            (Some(a), Input::Point(b)) => {
                let (w, h) = ((b.x - a.x).abs(), (b.y - a.y).abs());
                if w < 1e-9 || h < 1e-9 {
                    return Step::Message("크기가 0입니다.".into());
                }
                let (lo, hi) = ctx.doc.model_bounds().unwrap_or((DVec3::ZERO, DVec3::splat(100.0)));
                let size = (hi - lo).truncate().max(glam::DVec2::splat(1e-6));
                // The whole model, with a little room around it.
                let view_height = size.y.max(size.x * h / w) * 1.05;
                let c = (lo + hi) * 0.5;
                let v = crate::doc::Viewport {
                    center: ((a + b) * 0.5).with_z(0.0),
                    width: w,
                    height: h,
                    target: DVec3::ZERO,
                    dir: DVec3::Z,
                    view_center: c.truncate(),
                    view_height,
                    twist: 0.0,
                    on: true,
                    frozen: Vec::new(),
                    clip: None,
                };
                Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Viewport(Box::new(v))))], false)
            }
            (_, Input::Enter) => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        self.first.map(|a| vec![poly(&geom::rect_corners(a, c, DVec3::Z), ctx.normal, true)]).unwrap_or_default()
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

// ---------------------------------------------------------------------------
// Move / copy / rotate / scale / mirror

#[derive(Clone, Copy, PartialEq)]
pub enum Xform {
    Move,
    Copy,
    Rotate,
    Scale,
    Mirror,
}

pub struct XformCmd {
    kind: Xform,
    sel: Vec<usize>,
    base: Option<DVec3>,
    /// Mirror: second point given, waiting for "erase source?".
    mirror_line: Option<DVec3>,
}

impl XformCmd {
    pub fn new(kind: Xform) -> Self {
        XformCmd { kind, sel: Vec::new(), base: None, mirror_line: None }
    }

    fn matrix(&self, base: DVec3, value: XValue, n: DVec3) -> Option<DMat4> {
        Some(match (self.kind, value) {
            (Xform::Move | Xform::Copy, XValue::Point(p)) => DMat4::from_translation(p - base),
            (Xform::Rotate, XValue::Point(p)) => geom::rotation_about(base, n, plane_angle(base, p, n)?),
            (Xform::Rotate, XValue::Number(deg)) => geom::rotation_about(base, n, deg.to_radians()),
            (Xform::Scale, XValue::Point(p)) => geom::scale_about(base, nonzero(base.distance(p))?),
            (Xform::Scale, XValue::Number(f)) => geom::scale_about(base, nonzero(f)?),
            (Xform::Mirror, XValue::Point(p)) => {
                let m = (p - base).cross(n);
                if m.length() < 1e-12 {
                    return None;
                }
                geom::mirror_across(base, m)
            }
            _ => return None,
        })
    }

    fn transformed(&self, ctx: &Ctx, m: &DMat4) -> Vec<Geom> {
        self.sel.iter().filter_map(|i| ctx.doc.entities.get(*i)).map(|e| geom::transform(&e.geom, m)).collect()
    }

    fn apply(&self, ctx: &Ctx, m: &DMat4, keep_source: bool) -> Vec<Op> {
        self.sel
            .iter()
            .filter_map(|i| ctx.doc.entities.get(*i).map(|e| (i, e)))
            .map(|(i, e)| {
                let g = geom::transform(&e.geom, m);
                if keep_source { Op::Add(Entity { geom: g, ..e.clone() }) } else { Op::Set(*i, g) }
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
enum XValue {
    Point(DVec3),
    Number(f64),
}

fn nonzero(f: f64) -> Option<f64> {
    (f.abs() > 1e-12).then_some(f)
}

/// Angle of `p` around `base` in the working plane.
fn plane_angle(base: DVec3, p: DVec3, n: DVec3) -> Option<f64> {
    let (ax, ay) = geom::plane_axes(n);
    let d = p - base;
    let (x, y) = (d.dot(ax), d.dot(ay));
    (x.abs() + y.abs() > 1e-12).then(|| y.atan2(x))
}

impl Command for XformCmd {
    fn name(&self) -> &'static str {
        match self.kind {
            Xform::Move => "이동",
            Xform::Copy => "복사",
            Xform::Rotate => "회전",
            Xform::Scale => "축척",
            Xform::Mirror => "대칭",
        }
    }
    fn prompt(&self) -> String {
        if self.mirror_line.is_some() {
            return "원본 객체를 지우시겠습니까? [예(Y)/아니오(N)] <아니오>:".into();
        }
        match (self.kind, self.base) {
            (Xform::Mirror, None) => "대칭선의 첫 번째 점 지정:".into(),
            (Xform::Mirror, Some(_)) => "대칭선의 두 번째 점 지정:".into(),
            (_, None) => "기준점 지정:".into(),
            (Xform::Move | Xform::Copy, Some(_)) => "두 번째 점 지정:".into(),
            (Xform::Rotate, Some(_)) => "회전 각도 지정 (도):".into(),
            (Xform::Scale, Some(_)) => "축척 비율 지정:".into(),
        }
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, _: &Ctx) -> Step {
        self.sel = sel;
        Step::Continue
    }
    fn wants_number(&self) -> bool {
        self.base.is_some() && matches!(self.kind, Xform::Rotate | Xform::Scale)
    }
    fn base(&self) -> Option<DVec3> {
        self.base
    }
    fn working_set(&self) -> &[usize] {
        &self.sel
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if let Some(p2) = self.mirror_line {
            let erase = matches!(&inp, Input::Text(t) if t == "Y" || t == "예");
            let m = self.matrix(self.base.unwrap(), XValue::Point(p2), ctx.normal).unwrap();
            return Step::Commit(self.apply(ctx, &m, !erase), false);
        }
        let Some(base) = self.base else {
            return match inp {
                Input::Point(p) => {
                    self.base = Some(p);
                    Step::Continue
                }
                Input::Enter => Step::Done,
                _ => Step::Message("기준점을 지정하세요.".into()),
            };
        };
        let value = match inp {
            Input::Point(p) => XValue::Point(p),
            Input::Number(v) => XValue::Number(v),
            Input::Enter => return Step::Done,
            _ => return Step::Message("값이 올바르지 않습니다.".into()),
        };
        let Some(m) = self.matrix(base, value, ctx.normal) else {
            return Step::Message("값이 올바르지 않습니다.".into());
        };
        match (self.kind, value) {
            (Xform::Mirror, XValue::Point(p)) => {
                self.mirror_line = Some(p);
                Step::Continue
            }
            (Xform::Copy, _) => Step::Commit(self.apply(ctx, &m, true), true),
            _ => Step::Commit(self.apply(ctx, &m, false), false),
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        let Some(base) = self.base else { return Vec::new() };
        let target = self.mirror_line.unwrap_or(c);
        let Some(m) = self.matrix(base, XValue::Point(target), ctx.normal) else { return Vec::new() };
        let mut out = self.transformed(ctx, &m);
        out.push(line(base, target));
        out
    }
}

pub struct EraseCmd;

impl Command for EraseCmd {
    fn name(&self) -> &'static str {
        "지우기"
    }
    fn prompt(&self) -> String {
        String::new()
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, _: &Ctx) -> Step {
        Step::Commit(vec![Op::Delete(sel)], false)
    }
    fn input(&mut self, _: Input, _: &Ctx) -> Step {
        Step::Done
    }
}

// ---------------------------------------------------------------------------

#[derive(Default)]
pub struct OffsetCmd {
    dist: Option<f64>,
    target: Option<usize>,
}


impl Command for OffsetCmd {
    fn name(&self) -> &'static str {
        "간격띄우기"
    }
    fn prompt(&self) -> String {
        match (self.dist, self.target) {
            (None, _) => "간격띄우기 거리 지정:".into(),
            (Some(_), None) => "간격띄울 객체 선택 <Enter: 끝>:".into(),
            (Some(_), Some(_)) => "간격띄울 쪽의 점 지정:".into(),
        }
    }
    fn wants_number(&self) -> bool {
        self.dist.is_none()
    }
    fn wants_pick(&self) -> bool {
        self.dist.is_some() && self.target.is_none()
    }
    fn working_set(&self) -> &[usize] {
        self.target.as_slice()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.dist, self.target, inp) {
            (None, _, Input::Number(d)) if d > 0.0 => {
                self.dist = Some(d);
                Step::Continue
            }
            (Some(_), None, Input::Pick(Some(i), _)) => {
                if geom::offset(&ctx.doc.entities[i].geom, 1.0, DVec3::ZERO, ctx.normal).is_none() {
                    return Step::Message("이 객체는 간격띄우기를 할 수 없습니다.".into());
                }
                self.target = Some(i);
                Step::Continue
            }
            (Some(d), Some(i), Input::Point(p)) => {
                self.target = None;
                let e = &ctx.doc.entities[i];
                match geom::offset(&e.geom, d, p, ctx.normal) {
                    Some(g) => Step::Commit(vec![Op::Add(Entity { geom: g, ..e.clone() })], true),
                    None => Step::Message("간격띄우기를 할 수 없습니다.".into()),
                }
            }
            (_, _, Input::Enter) => Step::Done,
            (None, _, _) => Step::Message("양수 거리를 입력하세요.".into()),
            _ => Step::Continue,
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match (self.dist, self.target) {
            (Some(d), Some(i)) => geom::offset(&ctx.doc.entities[i].geom, d, c, ctx.normal).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// 3D

#[derive(Default)]
pub struct BoxCmd {
    pts: Vec<DVec3>,
}

impl Command for BoxCmd {
    fn name(&self) -> &'static str {
        "상자"
    }
    fn prompt(&self) -> String {
        ["첫 번째 구석점 지정:", "다른 구석점 지정:", "높이 지정:"][self.pts.len().min(2)].into()
    }
    fn wants_number(&self) -> bool {
        self.pts.len() == 2
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        let h = match inp {
            Input::Point(p) if self.pts.len() < 2 => {
                self.pts.push(p);
                return Step::Continue;
            }
            Input::Point(p) => p.distance(self.pts[1]),
            Input::Number(h) => h,
            Input::Enter => return Step::Done,
            _ => return Step::Continue,
        };
        if h.abs() < 1e-12 || self.pts.len() < 2 {
            return Step::Message("높이는 0이 아니어야 합니다.".into());
        }
        let g = geom::make_box(self.pts[0], self.pts[1], ctx.normal, h);
        Step::Commit(vec![Op::Add(ctx.new_entity(g))], false)
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match self.pts.len() {
            1 => vec![poly(&geom::rect_corners(self.pts[0], c, ctx.normal), ctx.normal, true)],
            2 => {
                let h = c.distance(self.pts[1]).max(1e-9);
                vec![geom::make_box(self.pts[0], self.pts[1], ctx.normal, h)]
            }
            _ => Vec::new(),
        }
    }
}

#[derive(Default)]
pub struct ExtrudeCmd {
    sel: Vec<usize>,
    anchor: Option<DVec3>,
}

impl Command for ExtrudeCmd {
    fn name(&self) -> &'static str {
        "돌출"
    }
    fn prompt(&self) -> String {
        "돌출 높이 지정:".into()
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, ctx: &Ctx) -> Step {
        self.sel = sel.into_iter().filter(|i| geom::closed_profile(&ctx.doc.entities[*i].geom).is_some()).collect();
        if self.sel.is_empty() {
            return Step::Message("닫힌 폴리선이나 원을 선택해야 합니다.".into());
        }
        self.anchor = geom::closed_profile(&ctx.doc.entities[self.sel[0]].geom).map(|p| p.0[0]);
        Step::Continue
    }
    fn wants_number(&self) -> bool {
        true
    }
    fn base(&self) -> Option<DVec3> {
        self.anchor
    }
    fn working_set(&self) -> &[usize] {
        &self.sel
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if self.sel.is_empty() {
            return Step::Done;
        }
        let h = match inp {
            Input::Number(h) => h,
            Input::Point(p) => p.distance(self.anchor.unwrap_or(p)),
            Input::Enter => return Step::Done,
            _ => return Step::Continue,
        };
        if h.abs() < 1e-12 {
            return Step::Message("높이는 0이 아니어야 합니다.".into());
        }
        let mut ops: Vec<Op> = self
            .sel
            .iter()
            .filter_map(|i| {
                let e = &ctx.doc.entities[*i];
                geom::extrude(&e.geom, h).map(|g| Op::Add(Entity { geom: g, ..e.clone() }))
            })
            .collect();
        ops.push(Op::Delete(self.sel.clone()));
        Step::Commit(ops, false)
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        let Some(a) = self.anchor else { return Vec::new() };
        let h = c.distance(a).max(1e-9);
        self.sel.iter().filter_map(|i| geom::extrude(&ctx.doc.entities[*i].geom, h)).collect()
    }
}

// ---------------------------------------------------------------------------

/// Union, subtract, intersect of solids (and closed meshes: boxes,
/// extrusions).
pub struct BoolCmd {
    op: solid::Op,
    /// Subtract: what to keep, chosen first.
    keep: Option<Vec<usize>>,
}

impl BoolCmd {
    pub fn new(op: solid::Op) -> Self {
        BoolCmd { op, keep: None }
    }
}

impl Command for BoolCmd {
    fn name(&self) -> &'static str {
        match self.op {
            solid::Op::Union => "합집합",
            solid::Op::Subtract => "차집합",
            solid::Op::Intersect => "교집합",
        }
    }
    fn prompt(&self) -> String {
        "".into()
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn select_prompt(&self) -> Option<String> {
        match (self.op, &self.keep) {
            (solid::Op::Subtract, None) => Some("남길 솔리드 선택".into()),
            (solid::Op::Subtract, Some(_)) => Some("빼낼 솔리드 선택".into()),
            (solid::Op::Union, _) => Some("합칠 솔리드 선택".into()),
            (solid::Op::Intersect, _) => Some("겹칠 솔리드 선택".into()),
        }
    }
    fn selected(&mut self, sel: Vec<usize>, ctx: &Ctx) -> Step {
        let mut sel: Vec<usize> = sel.into_iter().filter(|i| !matches!(ctx.doc.entities[*i].geom, Geom::Insert(_))).collect();
        sel.sort();
        sel.dedup();
        if self.op == solid::Op::Subtract && self.keep.is_none() {
            if sel.is_empty() {
                return Step::Fail("선택한 솔리드가 없습니다.".into());
            }
            self.keep = Some(sel);
            return Step::SelectMore;
        }
        let keep = self.keep.take().unwrap_or_default();
        let sel: Vec<usize> = sel.into_iter().filter(|i| !keep.contains(i)).collect();
        let all: Vec<usize> = keep.iter().chain(&sel).copied().collect();
        let mut meshes = Vec::new();
        for &i in &all {
            match solid::closed_mesh(&ctx.doc.entities[i].geom) {
                Some(m) => meshes.push(m),
                None => {
                    return Step::Fail(format!("{}은(는) 닫힌 솔리드가 아니라서 쓸 수 없습니다. 상자·돌출·3D 솔리드를 선택하세요.", ctx.doc.entities[i].geom.kind_name()));
                }
            }
        }
        let need = if self.op == solid::Op::Subtract { !sel.is_empty() && !keep.is_empty() } else { all.len() >= 2 };
        if !need {
            return Step::Fail("솔리드를 두 개 이상 선택해야 합니다.".into());
        }
        let first = if keep.is_empty() { 0 } else { keep.len() };
        match solid::combine(&meshes, first, self.op) {
            Ok(result) => {
                let mut ops = Vec::new();
                if let Some(s) = result {
                    let base = &ctx.doc.entities[all[0]];
                    ops.push(Op::Add(Entity { geom: Geom::Solid(Box::new(s)), ..base.clone() }));
                }
                ops.push(Op::Delete(all));
                Step::Commit(ops, false)
            }
            Err(e) => Step::Fail(format!("계산하지 못했습니다: {e}")),
        }
    }
    fn input(&mut self, _inp: Input, _ctx: &Ctx) -> Step {
        Step::Done
    }
}

// ---------------------------------------------------------------------------

/// Dragging a grip of a selected entity.
pub struct GripCmd {
    pub entity: usize,
    pub grip: usize,
    pub from: DVec3,
}

impl Command for GripCmd {
    fn name(&self) -> &'static str {
        "그립 편집"
    }
    fn prompt(&self) -> String {
        "새 위치 지정:".into()
    }
    fn base(&self) -> Option<DVec3> {
        Some(self.from)
    }
    fn working_set(&self) -> &[usize] {
        std::slice::from_ref(&self.entity)
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                let g = geom::apply_grip(&ctx.doc.entities[self.entity].geom, self.grip, p);
                Step::Commit(vec![Op::Set(self.entity, g)], false)
            }
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, c: DVec3, ctx: &Ctx) -> Vec<Geom> {
        vec![geom::apply_grip(&ctx.doc.entities[self.entity].geom, self.grip, c), line(self.from, c)]
    }
}

// ---------------------------------------------------------------------------

/// Height of the last text placed, so the next one defaults to it.
static LAST_TEXT_HEIGHT: std::sync::Mutex<Option<f64>> = std::sync::Mutex::new(None);

pub fn default_text_height(doc: &Document) -> f64 {
    LAST_TEXT_HEIGHT.lock().unwrap().unwrap_or_else(|| doc.suggested_text_height())
}

/// Single-line text, line after line (AutoCAD DTEXT).
#[derive(Default)]
pub struct TextCmd {
    pos: Option<DVec3>,
    height: Option<f64>,
    rotation: Option<f64>,
    lines: usize,
}

impl TextCmd {
    fn line_pos(&self, normal: DVec3) -> Option<DVec3> {
        let (p, h, r) = (self.pos?, self.height?, self.rotation?);
        let (ox, oy) = crate::doc::ocs_axes(normal);
        let x = ox * r.cos() + oy * r.sin();
        let y = normal.cross(x);
        Some(p - y * h * crate::text::LINE_SPACING * self.lines as f64)
    }
}

impl Command for TextCmd {
    fn name(&self) -> &'static str {
        "문자"
    }
    fn prompt(&self) -> String {
        match (self.pos, self.height, self.rotation) {
            (None, ..) => "시작점 지정".into(),
            (_, None, _) => "높이 지정 <Enter: 현재 값>".into(),
            (_, _, None) => "회전 각도 <0>".into(),
            _ if self.lines == 0 => "문자 입력 (Enter: 다음 줄, 빈 줄 Enter: 끝)".into(),
            _ => "다음 줄 입력 (빈 줄 Enter: 끝)".into(),
        }
    }
    fn wants_number(&self) -> bool {
        self.pos.is_some() && (self.height.is_none() || self.rotation.is_none())
    }
    fn wants_text(&self) -> bool {
        self.rotation.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        if self.rotation.is_none() { self.pos } else { None }
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if self.pos.is_none() {
            return match inp {
                Input::Point(p) => {
                    self.pos = Some(p);
                    Step::Continue
                }
                Input::Enter => Step::Done,
                _ => Step::Message("문자를 놓을 점을 지정하세요.".into()),
            };
        }
        if self.height.is_none() {
            let h = match inp {
                Input::Number(v) => v,
                Input::Point(p) => p.distance(self.pos.unwrap()),
                Input::Enter => default_text_height(ctx.doc),
                _ => return Step::Message("높이를 숫자로 입력하세요.".into()),
            };
            if h <= 0.0 {
                return Step::Message("높이는 0보다 커야 합니다.".into());
            }
            *LAST_TEXT_HEIGHT.lock().unwrap() = Some(h);
            self.height = Some(h);
            return Step::Continue;
        }
        if self.rotation.is_none() {
            let r = match inp {
                Input::Number(v) => v.to_radians(),
                Input::Point(p) => geom::angle_in_plane(self.pos.unwrap(), ctx.normal, p),
                Input::Enter => 0.0,
                _ => return Step::Message("각도를 숫자로 입력하세요.".into()),
            };
            self.rotation = Some(r);
            return Step::Continue;
        }
        let text = match inp {
            Input::Raw(t) | Input::Text(t) => t,
            Input::Number(v) => v.to_string(),
            Input::Enter => return Step::Done,
            Input::Point(p) => {
                // A click starts a new block of text there.
                self.pos = Some(p);
                self.lines = 0;
                return Step::Continue;
            }
            Input::Pick(..) => return Step::Continue,
        };
        if text.is_empty() {
            return Step::Done;
        }
        let Some(at) = self.line_pos(ctx.normal) else { return Step::Done };
        let style = ctx.doc.current_text_style();
        let mut t = crate::doc::Text::new(text, at, self.height.unwrap(), &style);
        t.normal = ctx.normal;
        t.rotation = self.rotation.unwrap();
        self.lines += 1;
        Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Text(Box::new(t))))], true)
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match (self.pos, self.height, self.rotation) {
            (Some(p), None, _) | (Some(p), Some(_), None) => vec![line(p, cursor)],
            (Some(_), Some(h), Some(r)) => {
                // Text cursor at the next line's start.
                let Some(at) = self.line_pos(ctx.normal) else { return Vec::new() };
                let (ox, oy) = crate::doc::ocs_axes(ctx.normal);
                let x = ox * r.cos() + oy * r.sin();
                let y = ctx.normal.cross(x);
                vec![line(at - y * h * 0.2, at + y * h * 1.1), line(at, at + x * h * 0.7)]
            }
            _ => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Trim / extend / fillet / chamfer

/// Trim (or extend) whatever is clicked, against every other object.
pub struct TrimCmd {
    pub extend: bool,
}

impl Command for TrimCmd {
    fn name(&self) -> &'static str {
        if self.extend { "연장" } else { "자르기" }
    }
    fn prompt(&self) -> String {
        if self.extend { "연장할 객체의 끝 쪽을 클릭 <Enter: 끝>".into() } else { "자를 부분을 클릭 <Enter: 끝>".into() }
    }
    fn wants_pick(&self) -> bool {
        true
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Pick(Some(i), at) => {
                if self.extend {
                    match crate::edit::extend(ctx.doc, i, at) {
                        Ok(g) => Step::Commit(vec![Op::Set(i, g)], true),
                        Err(m) => Step::Message(m.into()),
                    }
                } else {
                    match crate::edit::trim(ctx.doc, i, at).0 {
                        crate::edit::TrimResult::Pieces(mut pieces) => {
                            let mut ops = Vec::new();
                            if pieces.is_empty() {
                                ops.push(Op::Delete(vec![i]));
                            } else {
                                let e = &ctx.doc.entities[i];
                                let rest = pieces.split_off(1);
                                ops.push(Op::Set(i, pieces.pop().unwrap()));
                                ops.extend(rest.into_iter().map(|g| Op::Add(Entity { geom: g, ..e.clone() })));
                            }
                            Step::Commit(ops, true)
                        }
                        crate::edit::TrimResult::Nothing(m) => Step::Message(m.into()),
                    }
                }
            }
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        let Some(i) = ctx.hover else { return Vec::new() };
        if self.extend {
            crate::edit::extend(ctx.doc, i, cursor).into_iter().collect()
        } else {
            crate::edit::trim(ctx.doc, i, cursor).1.into_iter().collect()
        }
    }
}

static LAST_FILLET: std::sync::Mutex<f64> = std::sync::Mutex::new(0.0);
static LAST_CHAMFER: std::sync::Mutex<(f64, f64)> = std::sync::Mutex::new((0.0, 0.0));

/// Fillet (round) or chamfer (bevel) the corner between two lines.
pub struct CornerCmd {
    chamfer: bool,
    first: Option<(usize, DVec3)>,
    /// Typing a value: 0 = radius / first distance, 1 = second distance.
    entering: Option<u8>,
}

impl CornerCmd {
    fn new(chamfer: bool) -> Self {
        CornerCmd { chamfer, first: None, entering: None }
    }

    fn run(&self, ctx: &Ctx, i: usize, p1: DVec3, j: usize, p2: DVec3) -> Result<crate::edit::CornerEdit, &'static str> {
        if i == j && matches!(ctx.doc.entities[i].geom, Geom::Polyline { .. }) {
            let kind = if self.chamfer {
                let (a, b) = *LAST_CHAMFER.lock().unwrap();
                crate::edit::CornerKind::Cut(a, b)
            } else {
                crate::edit::CornerKind::Round(*LAST_FILLET.lock().unwrap())
            };
            return crate::edit::corner_poly(ctx.doc, i, p1, p2, kind);
        }
        if self.chamfer {
            let (a, b) = *LAST_CHAMFER.lock().unwrap();
            crate::edit::chamfer(ctx.doc, i, p1, j, p2, a, b)
        } else {
            crate::edit::fillet(ctx.doc, i, p1, j, p2, *LAST_FILLET.lock().unwrap(), ctx.normal)
        }
    }
}

impl Command for CornerCmd {
    fn name(&self) -> &'static str {
        if self.chamfer { "모따기" } else { "모깎기" }
    }
    fn prompt(&self) -> String {
        match self.entering {
            Some(0) if self.chamfer => return format!("첫 번째 모따기 거리 <{}>", LAST_CHAMFER.lock().unwrap().0),
            Some(_) if self.chamfer => return format!("두 번째 모따기 거리 <{}>", LAST_CHAMFER.lock().unwrap().1),
            Some(_) => return format!("모깎기 반지름 <{}>", LAST_FILLET.lock().unwrap()),
            None => {}
        }
        let which = if self.first.is_none() { "첫 번째" } else { "두 번째" };
        if self.chamfer {
            let (a, b) = *LAST_CHAMFER.lock().unwrap();
            format!("{which} 선 선택 또는 [거리(D)] <거리 {a}, {b}>")
        } else {
            format!("{which} 선 선택 또는 [반지름(R)] <반지름 {}>", LAST_FILLET.lock().unwrap())
        }
    }
    fn wants_pick(&self) -> bool {
        self.entering.is_none()
    }
    fn wants_number(&self) -> bool {
        self.entering.is_some()
    }
    fn working_set(&self) -> &[usize] {
        match &self.first {
            Some((i, _)) => std::slice::from_ref(i),
            None => &[],
        }
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if let Some(k) = self.entering {
            let v = match inp {
                Input::Number(v) if v >= 0.0 => Some(v),
                Input::Enter => None,
                _ => return Step::Message("0 이상의 숫자를 입력하세요.".into()),
            };
            if self.chamfer {
                let mut c = LAST_CHAMFER.lock().unwrap();
                if let Some(v) = v {
                    if k == 0 {
                        *c = (v, v);
                    } else {
                        c.1 = v;
                    }
                }
                self.entering = if k == 0 { Some(1) } else { None };
            } else {
                if let Some(v) = v {
                    *LAST_FILLET.lock().unwrap() = v;
                }
                self.entering = None;
            }
            return Step::Continue;
        }
        match inp {
            Input::Text(t) if matches!(t.as_str(), "R" | "D" | "반지름" | "거리") => {
                self.entering = Some(0);
                Step::Continue
            }
            Input::Pick(Some(i), p) => match self.first {
                None => {
                    if !matches!(ctx.doc.entities[i].geom, Geom::Line(..) | Geom::Polyline { .. }) {
                        return Step::Message("선이나 폴리선의 변을 선택하세요.".into());
                    }
                    self.first = Some((i, p));
                    Step::Continue
                }
                Some((a, pa)) => match self.run(ctx, a, pa, i, p) {
                    Ok(r) => {
                        self.first = None;
                        let e = &ctx.doc.entities[a];
                        // A line used up entirely by the corner goes away.
                        let set = |k: usize, g: Geom| match g {
                            Geom::Line(p, q) if p.distance(q) < 1e-9 => Op::Delete(vec![k]),
                            g => Op::Set(k, g),
                        };
                        let mut ops = vec![set(a, r.first)];
                        ops.extend(r.second.map(|g| set(i, g)));
                        ops.extend(r.joint.map(|g| Op::Add(Entity { geom: g, ..e.clone() })));
                        Step::Commit(ops, true)
                    }
                    Err(m) => Step::Message(m.into()),
                },
            },
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match (self.first, ctx.hover) {
            (Some((a, pa)), Some(i)) => match self.run(ctx, a, pa, i, cursor) {
                Ok(r) => [Some(r.first), r.second, r.joint].into_iter().flatten().collect(),
                Err(_) => Vec::new(),
            },
            _ => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Ellipse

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
        Some(Geom::Ellipse(Box::new(crate::doc::Ellipse { center: c, major, ratio, start: 0.0, end: std::f64::consts::TAU, normal: n })))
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

// ---------------------------------------------------------------------------
// Hatch

struct HatchSettings {
    pattern: String,
    scale: Option<f64>,
    angle: f64,
}

static HATCH: std::sync::Mutex<HatchSettings> = std::sync::Mutex::new(HatchSettings { pattern: String::new(), scale: None, angle: 0.0 });

fn hatch_settings(doc: &Document) -> (String, f64, f64) {
    let h = HATCH.lock().unwrap();
    let pattern = if h.pattern.is_empty() { "ANSI31".to_string() } else { h.pattern.clone() };
    // Pattern spacing tied to the drawing's text size by default.
    let scale = h.scale.unwrap_or_else(|| doc.suggested_text_height() / 2.5);
    (pattern, scale, h.angle)
}

#[derive(Default)]
pub struct HatchCmd {
    /// Waiting for: 1 pattern name, 2 scale, 3 angle.
    option: u8,
    /// The drawing's areas, worked out once and reused while the cursor
    /// moves (keyed by entity count and plane height).
    regions: std::sync::Mutex<Option<(usize, u64, std::sync::Arc<crate::hatch::Regions>)>>,
}

impl HatchCmd {
    fn boundary(&self, p: DVec3, ctx: &Ctx) -> Option<Vec<Vec<DVec3>>> {
        let z = p.dot(ctx.normal);
        let key = (ctx.doc.entities.len(), z.to_bits());
        let regions = {
            let mut cache = self.regions.lock().unwrap();
            match cache.as_ref() {
                Some((n, zb, r)) if (*n, *zb) == key => r.clone(),
                _ => {
                    let r = std::sync::Arc::new(crate::hatch::Regions::new(ctx.doc, ctx.normal, z));
                    *cache = Some((key.0, key.1, r.clone()));
                    r
                }
            }
        };
        regions.boundary(p)
    }
}

impl Command for HatchCmd {
    fn name(&self) -> &'static str {
        "해치"
    }
    fn prompt(&self) -> String {
        let (p, s, a) = {
            let h = HATCH.lock().unwrap();
            (h.pattern.clone(), h.scale, h.angle)
        };
        match self.option {
            1 => {
                let names: Vec<&str> = crate::hatch::pattern_names().map(|(n, _)| n).collect();
                format!("패턴 이름 [{}]", names.join(", "))
            }
            2 => format!("축척 <{}>", s.map(crate::dim::format_value).unwrap_or("자동".into())),
            3 => format!("각도 <{}>", crate::dim::format_value(a.to_degrees())),
            _ => format!("내부 점 클릭 또는 [패턴(P)/축척(S)/각도(A)] <{}>", if p.is_empty() { "ANSI31" } else { &p }),
        }
    }
    fn wants_number(&self) -> bool {
        matches!(self.option, 2 | 3)
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.option, inp) {
            (1, Input::Text(t)) => {
                if crate::hatch::pattern(&t).is_none() {
                    return Step::Message(format!("알 수 없는 패턴: {t}"));
                }
                HATCH.lock().unwrap().pattern = t;
                self.option = 0;
                Step::Continue
            }
            (2, Input::Number(v)) if v > 0.0 => {
                HATCH.lock().unwrap().scale = Some(v);
                self.option = 0;
                Step::Continue
            }
            (3, Input::Number(v)) => {
                HATCH.lock().unwrap().angle = v.to_radians();
                self.option = 0;
                Step::Continue
            }
            (1..=3, Input::Enter) => {
                self.option = 0;
                Step::Continue
            }
            (0, Input::Text(t)) => {
                self.option = match t.as_str() {
                    "P" | "패턴" => 1,
                    "S" | "축척" => 2,
                    "A" | "각도" => 3,
                    _ => return Step::Message("P, S, A 중에서 고르세요.".into()),
                };
                Step::Continue
            }
            (0, Input::Point(p)) => match self.boundary(p, ctx) {
                Some(loops) => {
                    let (name, scale, angle) = hatch_settings(ctx.doc);
                    let h = crate::hatch::new_hatch(loops, ctx.normal, &name, scale, angle);
                    Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Hatch(Box::new(h))))], true)
                }
                None => Step::Message("클릭한 점을 둘러싼 닫힌 경계가 없습니다. 선이 서로 만나는지 확인하세요.".into()),
            },
            (0, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if self.option != 0 {
            return Vec::new();
        }
        // The hatch a click here would make, with its boundary.
        match self.boundary(cursor, ctx) {
            Some(loops) => {
                let (name, scale, angle) = hatch_settings(ctx.doc);
                let mut out: Vec<Geom> = loops.iter().map(|l| poly(l, ctx.normal, true)).collect();
                let h = crate::hatch::new_hatch(loops, ctx.normal, &name, scale, angle);
                if !h.solid {
                    out.push(Geom::Hatch(Box::new(h)));
                }
                out
            }
            None => Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Dimensions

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
fn line_cross(a0: DVec3, a1: DVec3, b0: DVec3, b1: DVec3, n: DVec3) -> Option<DVec3> {
    let (ox, oy) = crate::doc::ocs_axes(n);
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
        let (ox, oy) = crate::doc::ocs_axes(n);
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
        let d = crate::doc::Dim {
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
        (crate::dim::measurement(&d) > 1e-9).then(|| Geom::Dim(Box::new(d)))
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
                    let a = crate::doc::point_on_circle(*center, *radius, *normal, *start);
                    let b = crate::doc::point_on_circle(*center, *radius, *normal, *end);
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

// ---------------------------------------------------------------------------
// Blocks

/// Block name the last insert used.
static LAST_BLOCK: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn valid_block_name(name: &str) -> Result<(), &'static str> {
    if name.is_empty() {
        return Err("이름을 입력하세요.");
    }
    if name.starts_with('*') || name.chars().any(|c| "<>/\\\":;?,|=`".contains(c)) {
        return Err("이름에 * < > / \\ \" : ; ? , | = ` 는 쓸 수 없습니다.");
    }
    Ok(())
}

#[derive(Default)]
pub struct BlockCmd {
    sel: Vec<usize>,
    name: Option<String>,
}

impl Command for BlockCmd {
    fn name(&self) -> &'static str {
        "블록"
    }
    fn prompt(&self) -> String {
        match &self.name {
            None => "블록 이름".into(),
            Some(_) => "기준점 지정".into(),
        }
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, _: &Ctx) -> Step {
        self.sel = sel;
        Step::Continue
    }
    fn wants_text(&self) -> bool {
        self.name.is_none()
    }
    fn working_set(&self) -> &[usize] {
        &self.sel
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (&self.name, inp) {
            (None, Input::Raw(t) | Input::Text(t)) => {
                let t = t.trim().to_string();
                if let Err(e) = valid_block_name(&t) {
                    return Step::Message(e.into());
                }
                if ctx.doc.block(&t).is_some() {
                    return Step::Message(format!("'{t}' 블록이 이미 있습니다. 다른 이름을 쓰세요."));
                }
                self.name = Some(t);
                Step::Continue
            }
            (Some(name), Input::Point(base)) => {
                // Entities stay where they are: the insert at the base point
                // puts them back in place.
                let ents: Vec<Entity> = self.sel.iter().filter_map(|&i| ctx.doc.entities.get(i).cloned()).collect();
                let block = std::sync::Arc::new(crate::doc::Block::new(name.clone(), base, ents));
                let mut ins = crate::doc::Insert::new(block.clone(), base);
                crate::block::sync_attribs(&mut ins);
                *LAST_BLOCK.lock().unwrap() = name.clone();
                Step::Commit(vec![Op::AddBlock(block), Op::Delete(self.sel.clone()), Op::Add(ctx.new_entity(Geom::Insert(Box::new(ins))))], false)
            }
            (_, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
}

#[derive(Default)]
pub struct InsertCmd {
    block: Option<std::sync::Arc<crate::doc::Block>>,
    scale: Option<f64>,
    rotation: f64,
    /// Waiting for: 1 scale, 2 rotation.
    option: u8,
    /// Placed at this point; asking attribute values, these so far.
    placed: Option<(DVec3, Vec<String>)>,
}

impl InsertCmd {
    fn make(&self, p: DVec3, ctx: &Ctx) -> Option<Geom> {
        let mut ins = crate::doc::Insert::new(self.block.clone()?, p);
        ins.scale = DVec3::splat(self.scale.unwrap_or(1.0));
        ins.rotation = self.rotation;
        ins.normal = ctx.normal;
        Some(Geom::Insert(Box::new(ins)))
    }

    /// The insert at `p` with these attribute values (defaults for the rest).
    fn finish(&self, p: DVec3, values: &[String], ctx: &Ctx) -> Step {
        let Some(Geom::Insert(mut ins)) = self.make(p, ctx) else { return Step::Done };
        let block = ins.block.clone();
        for (k, d) in crate::block::attdefs(&block).into_iter().enumerate() {
            let v = values.get(k).cloned().unwrap_or_else(|| d.text.text.clone());
            let a = crate::block::attrib_for(d, &ins, v);
            ins.attribs.push(a);
        }
        Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Insert(ins)))], false)
    }
}

impl Command for InsertCmd {
    fn name(&self) -> &'static str {
        "삽입"
    }
    fn prompt(&self) -> String {
        if let (Some(b), Some((_, vals))) = (&self.block, &self.placed)
            && let Some(d) = crate::block::attdefs(b).get(vals.len())
        {
            let ask = if d.prompt.is_empty() { &d.tag } else { &d.prompt };
            return format!("{ask} <{}>", d.text.text);
        }
        match (&self.block, self.option) {
            (None, _) => {
                let last = LAST_BLOCK.lock().unwrap().clone();
                if last.is_empty() { "블록 이름 (? = 목록)".into() } else { format!("블록 이름 (? = 목록) <{last}>") }
            }
            (_, 1) => format!("축척 <{}>", crate::dim::format_value(self.scale.unwrap_or(1.0))),
            (_, 2) => format!("회전 각도 <{}>", crate::dim::format_value(self.rotation.to_degrees())),
            _ => "삽입점 지정 또는 [축척(S)/회전(R)]".into(),
        }
    }
    fn wants_text(&self) -> bool {
        self.block.is_none() || self.placed.is_some()
    }
    fn wants_number(&self) -> bool {
        self.option != 0
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if let Some((p, mut vals)) = self.placed.take() {
            let d = self.block.as_ref().map(|b| crate::block::attdefs(b).len()).unwrap_or(0);
            match inp {
                Input::Raw(t) | Input::Text(t) => vals.push(t),
                Input::Enter => {
                    let b = self.block.clone().unwrap();
                    vals.push(crate::block::attdefs(&b)[vals.len()].text.text.clone());
                }
                _ => {}
            }
            if vals.len() >= d {
                return self.finish(p, &vals, ctx);
            }
            self.placed = Some((p, vals));
            return Step::Continue;
        }
        if self.block.is_none() {
            let name = match inp {
                Input::Raw(t) | Input::Text(t) => t.trim().to_string(),
                Input::Enter => LAST_BLOCK.lock().unwrap().clone(),
                _ => return Step::Continue,
            };
            let named: Vec<&str> = ctx.doc.blocks.iter().map(|b| b.name.as_str()).filter(|n| !n.starts_with('*')).collect();
            if name.is_empty() && named.len() != 1 {
                return Step::Message(if named.is_empty() { "도면에 블록이 없습니다. 먼저 블록(B)을 만드세요.".into() } else { "블록 이름을 입력하세요.".into() });
            }
            if name == "?" {
                return Step::Message(format!("블록: {}", named.join(", ")));
            }
            let name = if name.is_empty() { named[0].to_string() } else { name };
            match ctx.doc.block(&name) {
                Some(b) => {
                    *LAST_BLOCK.lock().unwrap() = b.name.clone();
                    self.block = Some(b.clone());
                    Step::Continue
                }
                None => Step::Message(format!("'{name}' 블록이 없습니다. ?를 입력하면 목록이 나옵니다.")),
            }
        } else {
            match (self.option, inp) {
                (1, Input::Number(v)) if v != 0.0 => {
                    self.scale = Some(v);
                    self.option = 0;
                    Step::Continue
                }
                (2, Input::Number(v)) => {
                    self.rotation = v.to_radians();
                    self.option = 0;
                    Step::Continue
                }
                (1 | 2, Input::Enter) => {
                    self.option = 0;
                    Step::Continue
                }
                (0, Input::Text(t)) => {
                    self.option = match t.as_str() {
                        "S" | "축척" => 1,
                        "R" | "회전" => 2,
                        _ => return Step::Message("S 또는 R을 입력하세요.".into()),
                    };
                    Step::Continue
                }
                (0, Input::Point(p)) => {
                    if self.block.as_ref().is_some_and(|b| !crate::block::attdefs(b).is_empty()) {
                        self.placed = Some((p, Vec::new()));
                        return Step::Continue;
                    }
                    self.finish(p, &[], ctx)
                }
                (_, Input::Enter) => Step::Done,
                _ => Step::Continue,
            }
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if let Some((p, _)) = &self.placed {
            return self.make(*p, ctx).into_iter().collect();
        }
        if self.option != 0 {
            return Vec::new();
        }
        self.make(cursor, ctx).into_iter().collect()
    }
}

/// Picks a new base point for the block in the block editor.
pub struct BaseCmd;

impl Command for BaseCmd {
    fn name(&self) -> &'static str {
        "기준점"
    }
    fn prompt(&self) -> String {
        "블록의 새 기준점 지정:".into()
    }
    fn input(&mut self, inp: Input, _: &Ctx) -> Step {
        match inp {
            Input::Point(p) => Step::SetBase(p),
            Input::Enter => Step::Done,
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
}

/// A wipeout: an area in the background colour, by its corners.
#[derive(Default)]
pub struct WipeoutCmd {
    pts: Vec<DVec3>,
}

impl Command for WipeoutCmd {
    fn name(&self) -> &'static str {
        "가림 영역"
    }
    fn prompt(&self) -> String {
        match self.pts.len() {
            0 => "첫 번째 점 지정:".into(),
            1 | 2 => "다음 점 지정:".into(),
            _ => "다음 점 지정 [명령 취소(U)] <Enter: 닫고 끝>:".into(),
        }
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                if self.pts.last().is_none_or(|q| q.distance(p) > 1e-9) {
                    self.pts.push(p);
                }
                Step::Continue
            }
            Input::Text(t) if t == "U" => {
                self.pts.pop();
                Step::Continue
            }
            Input::Enter if self.pts.len() >= 3 => Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Wipeout(std::mem::take(&mut self.pts))))], false),
            Input::Enter if self.pts.is_empty() => Step::Done,
            Input::Enter => Step::Message("점이 세 개 이상 있어야 합니다.".into()),
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        let mut pts = self.pts.clone();
        pts.push(c);
        if pts.len() < 2 {
            return Vec::new();
        }
        let verts = pts.into_iter().map(|pos| crate::doc::PolyVertex { pos, bulge: 0.0 }).collect();
        vec![Geom::Polyline { verts, normal: DVec3::Z, closed: true }]
    }
}

/// Links a picture: its file, where its lower-left corner goes, its width.
#[derive(Default)]
pub struct ImageCmd {
    file: Option<(String, [f64; 2])>,
    at: Option<DVec3>,
}

impl ImageCmd {
    fn image(&self, pos: DVec3, width: f64) -> Option<Geom> {
        let (path, size) = self.file.clone()?;
        let k = width / size[0];
        Some(Geom::Image(Box::new(crate::doc::Image { path, pos, u: DVec3::X * k, v: DVec3::Y * k, size, clip: None, ole: None, underlay: None })))
    }
}

impl Command for ImageCmd {
    fn name(&self) -> &'static str {
        "이미지"
    }
    fn prompt(&self) -> String {
        match (&self.file, self.at) {
            (None, _) => "이미지 파일 경로 (PNG, JPG, BMP, TIF, GIF):".into(),
            (Some(_), None) => "삽입점 (왼쪽 아래 모서리) 지정:".into(),
            (Some((_, s)), Some(_)) => format!("폭 지정 <{}>:", s[0]),
        }
    }
    fn wants_text(&self) -> bool {
        self.file.is_none()
    }
    fn wants_number(&self) -> bool {
        self.at.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        self.at
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (&self.file, self.at, inp) {
            (None, _, Input::Raw(t) | Input::Text(t)) => {
                let path = t.trim().trim_matches('"').to_string();
                if path.is_empty() {
                    return Step::Done;
                }
                match image::image_dimensions(&path) {
                    Ok((w, h)) => {
                        // Kept as a full path, so the drawing finds it from anywhere.
                        let full = std::fs::canonicalize(&path).map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or(path);
                        self.file = Some((full, [w as f64, h as f64]));
                        Step::Continue
                    }
                    Err(e) => Step::Message(format!("이미지를 읽을 수 없습니다: {e}")),
                }
            }
            (None, _, Input::Enter) => Step::Done,
            (Some(_), None, Input::Point(p)) => {
                self.at = Some(p);
                Step::Continue
            }
            (Some((_, s)), Some(at), inp) => {
                let width = match inp {
                    Input::Enter => s[0],
                    Input::Number(w) if w > 0.0 => w,
                    Input::Point(p) => (p - at).length(),
                    _ => return Step::Message("양수인 폭을 입력하세요.".into()),
                };
                match self.image(at, width) {
                    Some(g) if width > 0.0 => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                    _ => Step::Message("양수인 폭을 입력하세요.".into()),
                }
            }
            _ => Step::Message("값을 입력하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        let Some((_, s)) = &self.file else { return Vec::new() };
        let (pos, width) = match self.at {
            None => (c, s[0]),
            Some(at) => (at, (c - at).length().max(1e-9)),
        };
        let h = width * s[1] / s[0];
        let verts = [pos, pos + DVec3::X * width, pos + DVec3::new(width, h, 0.0), pos + DVec3::Y * h].into_iter().map(|pos| crate::doc::PolyVertex { pos, bulge: 0.0 }).collect();
        vec![Geom::Polyline { verts, normal: DVec3::Z, closed: true }]
    }
}

/// Defines an attribute: tag, prompt, default value, then where.
#[derive(Default)]
pub struct AttDefCmd {
    /// Tag, prompt, default as entered so far.
    given: Vec<String>,
}

impl AttDefCmd {
    fn make(&self, p: DVec3, ctx: &Ctx) -> Option<Geom> {
        let [tag, prompt, default] = self.given.as_slice() else { return None };
        let mut text = crate::doc::Text::new(default.clone(), p, ctx.doc.text_height, &ctx.doc.current_text_style());
        text.normal = ctx.normal;
        Some(Geom::AttDef(Box::new(crate::doc::AttDef { tag: tag.clone(), prompt: prompt.clone(), text, flags: 0 })))
    }
}

impl Command for AttDefCmd {
    fn name(&self) -> &'static str {
        "속성 정의"
    }
    fn prompt(&self) -> String {
        match self.given.len() {
            0 => "태그 입력 (예: 도면번호, 띄어쓰기 없이)".into(),
            1 => format!("프롬프트 입력 <{}>", self.given[0]),
            2 => "기본값 입력 <없음>".into(),
            _ => "삽입점 지정".into(),
        }
    }
    fn wants_text(&self) -> bool {
        self.given.len() < 3
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.given.len(), inp) {
            (0, Input::Raw(t) | Input::Text(t)) => {
                let t = t.trim().to_string();
                if t.is_empty() || t.contains(char::is_whitespace) {
                    return Step::Message("태그에는 띄어쓰기를 쓸 수 없습니다.".into());
                }
                self.given.push(t);
                Step::Continue
            }
            (0, Input::Enter) => Step::Done,
            (1, Input::Raw(t) | Input::Text(t)) => {
                self.given.push(t);
                Step::Continue
            }
            (1, Input::Enter) => {
                let tag = self.given[0].clone();
                self.given.push(tag);
                Step::Continue
            }
            (2, Input::Raw(t) | Input::Text(t)) => {
                self.given.push(t);
                Step::Continue
            }
            (2, Input::Enter) => {
                self.given.push(String::new());
                Step::Continue
            }
            (_, Input::Point(p)) => match self.make(p, ctx) {
                Some(g) => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                None => Step::Continue,
            },
            (_, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        self.make(cursor, ctx).into_iter().collect()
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
        let text = crate::tolerance::set_first_row("", *sym, tol, datums);
        let n = ctx.normal;
        Some(Geom::Tolerance(Box::new(crate::doc::Tolerance { text, pos: p, dir: crate::doc::ocs_axes(n).0, normal: n, height: default_text_height(ctx.doc) })))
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
            } else if let Some(c) = crate::tolerance::symbol_by_name(&t) {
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

/// Opens a block in the block editor: the insert under the cursor or
/// selected, or a block by name.
pub struct BEditCmd;

impl Command for BEditCmd {
    fn name(&self) -> &'static str {
        "블록 편집"
    }
    fn prompt(&self) -> String {
        let last = LAST_BLOCK.lock().unwrap().clone();
        if last.is_empty() { "편집할 블록 이름 (? = 목록)".into() } else { format!("편집할 블록 이름 (? = 목록) <{last}>") }
    }
    fn wants_text(&self) -> bool {
        true
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        let name = match inp {
            Input::Raw(t) | Input::Text(t) => t.trim().to_string(),
            Input::Enter => LAST_BLOCK.lock().unwrap().clone(),
            _ => return Step::Continue,
        };
        let named: Vec<&str> = ctx.doc.blocks.iter().map(|b| b.name.as_str()).filter(|n| !n.starts_with('*')).collect();
        if name == "?" || name.is_empty() {
            return Step::Message(if named.is_empty() { "도면에 블록이 없습니다.".into() } else { format!("블록: {}", named.join(", ")) });
        }
        match ctx.doc.block(&name) {
            Some(b) => {
                *LAST_BLOCK.lock().unwrap() = b.name.clone();
                Step::EditBlock(b.name.clone())
            }
            None => Step::Message(format!("'{name}' 블록이 없습니다. ?를 입력하면 목록이 나옵니다.")),
        }
    }
}

/// Leaves the block editor.
pub struct BCloseCmd;

impl Command for BCloseCmd {
    fn name(&self) -> &'static str {
        "블록 닫기"
    }
    fn prompt(&self) -> String {
        "변경 내용을 블록에 저장할까요? [예(Y)/아니오(N)] <Y>".into()
    }
    fn input(&mut self, inp: Input, _: &Ctx) -> Step {
        match inp {
            Input::Enter => Step::CloseBlock(true),
            Input::Text(t) if t == "Y" || t == "예" => Step::CloseBlock(true),
            Input::Text(t) if t == "N" || t == "아니오" => Step::CloseBlock(false),
            _ => Step::Message("Y 또는 N을 입력하세요.".into()),
        }
    }
}

/// Opens inserts back into their entities.
pub struct ExplodeCmd;

impl Command for ExplodeCmd {
    fn name(&self) -> &'static str {
        "분해"
    }
    fn prompt(&self) -> String {
        "분해할 블록 선택".into()
    }
    fn needs_selection(&self) -> bool {
        true
    }
    fn selected(&mut self, sel: Vec<usize>, ctx: &Ctx) -> Step {
        let mut ops = Vec::new();
        let mut gone = Vec::new();
        for &i in &sel {
            let Some(e) = ctx.doc.entities.get(i) else { continue };
            let Geom::Insert(ins) = &e.geom else { continue };
            // One level, as AutoCAD does: nested inserts stay inserts.
            let m = ins.matrix();
            for c in ins.shown() {
                // Attribute values come out as text below; constant
                // definitions as the text they show.
                let geom = match &c.geom {
                    Geom::AttDef(a) if a.constant() => Geom::Text(Box::new(a.text.clone())),
                    Geom::AttDef(_) => continue,
                    g => g.clone(),
                };
                let (layer, color) = (if c.layer == 0 { e.layer } else { c.layer }, if c.color == EntColor::ByBlock { e.color } else { c.color });
                let mut n = Entity::new(layer, color, crate::geom::transform(&geom, &m));
                n.linetype = if c.linetype.eq_ignore_ascii_case("BYBLOCK") { e.linetype.clone() } else { c.linetype.clone() };
                // Dashes keep their size on paper: the insert's scale goes in.
                n.ltscale = c.ltscale * (ins.scale.x.abs() + ins.scale.y.abs()) * 0.5;
                ops.push(Op::Add(n));
            }
            for a in ins.attribs.iter().filter(|a| !a.invisible) {
                ops.push(Op::Add(Entity::new(e.layer, e.color, Geom::Text(Box::new(a.text.clone())))));
            }
            gone.push(i);
        }
        if gone.is_empty() {
            return Step::Message("선택한 객체 중에 블록이 없습니다.".into());
        }
        ops.push(Op::Delete(gone));
        Step::Commit(ops, false)
    }
    fn input(&mut self, inp: Input, _: &Ctx) -> Step {
        match inp {
            Input::Enter => Step::Done,
            _ => Step::Continue,
        }
    }
}
