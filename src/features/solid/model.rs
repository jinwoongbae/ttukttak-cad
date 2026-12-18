//! 3D solids: boxes, extrusions, union/subtract/intersect.

use crate::entities::drawing::model::{Entity, Geom};
use crate::entities::drawing::geom;
use crate::entities::drawing::solid;
use glam::DVec3;
use crate::entities::session::command::*;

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
