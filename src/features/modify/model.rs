//! Changing what is there: move/copy/rotate/scale/mirror, erase, offset, trim/extend, fillet/chamfer, grips, explode.

use crate::entities::drawing::model::{Document, EntColor, Entity, Geom};
use crate::entities::drawing::geom;
use glam::{DMat4, DVec3};
use crate::entities::session::command::*;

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
pub enum XValue {
    Point(DVec3),
    Number(f64),
}

pub fn nonzero(f: f64) -> Option<f64> {
    (f.abs() > 1e-12).then_some(f)
}

/// Angle of `p` around `base` in the working plane.
pub fn plane_angle(base: DVec3, p: DVec3, n: DVec3) -> Option<f64> {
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

/// Dragging a grip of a selected entity.
pub struct GripCmd {
    pub entity: usize,
    pub grip: usize,
    pub from: DVec3,
}

impl GripCmd {
    /// Dragging grip `grip` of object `entity` (from where it is now).
    pub fn new(doc: &Document, entity: usize, grip: usize) -> Self {
        GripCmd { entity, grip, from: geom::grips(&doc.entities[entity].geom)[grip] }
    }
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

/// Trim (or extend) whatever is clicked, against every other object.
pub struct TrimCmd {
    pub extend: bool,
}

impl TrimCmd {
    /// Trim, or with `extend` extend.
    pub fn new(extend: bool) -> Self {
        TrimCmd { extend }
    }
}

impl Command for TrimCmd {
    fn name(&self) -> &'static str {
        if self.extend { "연장" } else { "자르기" }
    }
    fn preview_look(&self) -> PreviewLook {
        if self.extend { PreviewLook::Plain } else { PreviewLook::Removes }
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
                    match crate::features::modify::lib::extend(ctx.doc, i, at) {
                        Ok(g) => Step::Commit(vec![Op::Set(i, g)], true),
                        Err(m) => Step::Message(m.into()),
                    }
                } else {
                    match crate::features::modify::lib::trim(ctx.doc, i, at).0 {
                        crate::features::modify::lib::TrimResult::Pieces(mut pieces) => {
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
                        crate::features::modify::lib::TrimResult::Nothing(m) => Step::Message(m.into()),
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
            crate::features::modify::lib::extend(ctx.doc, i, cursor).into_iter().collect()
        } else {
            crate::features::modify::lib::trim(ctx.doc, i, cursor).1.into_iter().collect()
        }
    }
}

pub static LAST_FILLET: std::sync::Mutex<f64> = std::sync::Mutex::new(0.0);

pub static LAST_CHAMFER: std::sync::Mutex<(f64, f64)> = std::sync::Mutex::new((0.0, 0.0));

/// Fillet (round) or chamfer (bevel) the corner between two lines.
pub struct CornerCmd {
    chamfer: bool,
    first: Option<(usize, DVec3)>,
    /// Typing a value: 0 = radius / first distance, 1 = second distance.
    entering: Option<u8>,
}

impl CornerCmd {
    pub fn new(chamfer: bool) -> Self {
        CornerCmd { chamfer, first: None, entering: None }
    }

    fn run(&self, ctx: &Ctx, i: usize, p1: DVec3, j: usize, p2: DVec3) -> Result<crate::features::modify::lib::CornerEdit, &'static str> {
        if i == j && matches!(ctx.doc.entities[i].geom, Geom::Polyline { .. }) {
            let kind = if self.chamfer {
                let (a, b) = *LAST_CHAMFER.lock().unwrap();
                crate::features::modify::lib::CornerKind::Cut(a, b)
            } else {
                crate::features::modify::lib::CornerKind::Round(*LAST_FILLET.lock().unwrap())
            };
            return crate::features::modify::lib::corner_poly(ctx.doc, i, p1, p2, kind);
        }
        if self.chamfer {
            let (a, b) = *LAST_CHAMFER.lock().unwrap();
            crate::features::modify::lib::chamfer(ctx.doc, i, p1, j, p2, a, b)
        } else {
            crate::features::modify::lib::fillet(ctx.doc, i, p1, j, p2, *LAST_FILLET.lock().unwrap(), ctx.normal)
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
                let mut n = Entity::new(layer, color, crate::entities::drawing::geom::transform(&geom, &m));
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
