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
