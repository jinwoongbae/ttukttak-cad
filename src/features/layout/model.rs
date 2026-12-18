//! Sheets: viewports on a layout.

use crate::entities::drawing::model::Geom;
use crate::entities::drawing::geom;
use glam::DVec3;
use crate::entities::session::command::*;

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
                let v = crate::entities::drawing::model::Viewport {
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

// --- sheets -----------------------------------------------------------------

use crate::entities::session::Session;

/// A new empty sheet; its index.
/// Adds an empty sheet after the others; returns its index.
pub fn add(s: &mut Session) -> usize {
    let name = s.doc.new_layout_name();
    let order = s.doc.layouts.iter().map(|l| l.order).max().unwrap_or(0) + 1;
    s.edit_doc(None, |d| d.layouts.push(crate::entities::drawing::model::Layout { name, order, entities: Vec::new(), limits: None }));
    s.info(format!("배치를 추가했습니다: {}", s.doc.layouts.last().unwrap().name));
    s.doc.layouts.len() - 1
}

/// Renames sheet `k`; refused when another sheet has the name.
pub fn rename(s: &mut Session, k: usize, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || k >= s.doc.layouts.len() {
        return false;
    }
    if name.eq_ignore_ascii_case("Model") || name == "모형" || s.doc.layouts.iter().enumerate().any(|(j, l)| j != k && l.name.eq_ignore_ascii_case(name)) {
        s.error(format!("이미 있는 이름입니다: {name}"));
        return false;
    }
    let name = name.to_string();
    s.edit_doc(None, |d| d.layouts[k].name = name);
    true
}

/// Deletes sheet `k` with everything on it; shows the model if it was shown.
pub fn delete(s: &mut Session, k: usize) {
    if k >= s.doc.layouts.len() || s.block_edit.is_some() {
        return;
    }
    if s.doc.space == Some(k) {
        s.set_space(None);
    }
    let name = s.doc.layouts[k].name.clone();
    s.edit_doc(None, |d| {
        d.layouts.remove(k);
        if let Some(j) = d.space
            && j > k
        {
            d.space = Some(j - 1);
        }
    });
    s.info(format!("배치를 지웠습니다: {name}"));
}
