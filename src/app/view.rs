//! The view: standard views, zoom, the working plane, model and sheets.

use super::*;

impl App {
    pub(super) fn animate_to(&mut self, to: Camera, now: f64) {
        self.anim = Some((self.camera.clone(), to, now));
    }

    pub(super) fn fitted(&self, mut cam: Camera) -> Camera {
        if let Some((lo, hi)) = self.s.doc.bounds() {
            cam.fit(lo, hi, self.view_aspect);
        }
        cam
    }

    pub(super) fn set_view(&mut self, v: StdView, now: f64) {
        let mut to = self.camera.clone();
        to.set_view(v);
        let to = self.fitted(to);
        self.animate_to(to, now);
    }

    pub(super) fn zoom_extents(&mut self, now: f64) {
        let to = self.fitted(self.camera.clone());
        self.animate_to(to, now);
    }

    /// Working plane normal for the current view: world XY unless the view
    /// looks along it, then the nearest vertical world plane.
    pub(super) fn work_normal(&self) -> DVec3 {
        let b = self.camera.back();
        if b.z.abs() > 0.25 {
            DVec3::Z
        } else if b.x.abs() > b.y.abs() {
            DVec3::X * b.x.signum()
        } else {
            DVec3::Y * b.y.signum()
        }
    }

    /// Shows model space or a sheet, each with the view it had.
    pub(super) fn switch_space(&mut self, to: Option<usize>) {
        if to == self.s.doc.space {
            return;
        }
        if self.s.block_edit.is_some() {
            self.s.error("블록 편집 중에는 배치를 바꿀 수 없습니다");
            return;
        }
        self.s.set_space(to);
        self.follow_space();
    }

    /// The view of the space shown, when that changed (tabs, undo, a
    /// deleted sheet).
    pub(super) fn follow_space(&mut self) {
        let to = self.s.doc.space;
        if to == self.cam_space {
            return;
        }
        self.space_cams.insert(self.cam_space, self.camera.clone());
        self.cam_space = to;
        self.anim = None;
        match self.space_cams.get(&to) {
            Some(c) => self.camera = c.clone(),
            None => {
                // A sheet is flat: seen from above.
                self.camera.set_view(crate::shared::lib::camera::StdView::Top);
                self.camera.projection = Projection::Ortho;
                self.fit_pending = true;
            }
        }
    }

    pub(super) fn view_buttons(&mut self, ui: &mut egui::Ui, rect: Rect, now: f64) {
        let mut action: Option<Option<StdView>> = None;
        let mut toggle_proj = false;
        egui::Area::new(egui::Id::unique("view_buttons"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.right_top() + vec2(-8.0, 8.0))
            .pivot(Align2::RIGHT_TOP)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(30, 34, 40, 225))
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 1.0;
                            for (icon, label, v) in [(Icon::ViewTop, "위", StdView::Top), (Icon::ViewFront, "앞", StdView::Front), (Icon::ViewRight, "오른쪽", StdView::Right), (Icon::ViewIso, "등각", StdView::Iso)] {
                                if icon_button(ui, icon, label).clicked() {
                                    action = Some(Some(v));
                                }
                            }
                            if icon_button(ui, Icon::Fit, "전체 보기").clicked() {
                                action = Some(None);
                            }
                            ui.separator();
                            let persp = self.camera.projection == Projection::Perspective;
                            if ui.selectable_label(persp, egui::RichText::new("원근").size(12.0)).on_hover_text("원근 / 평행 투영").clicked() {
                                toggle_proj = true;
                            }
                        });
                    });
            });
        match action {
            Some(Some(v)) => self.set_view(v, now),
            Some(None) => self.zoom_extents(now),
            None => {}
        }
        if toggle_proj {
            self.camera.projection = match self.camera.projection {
                Projection::Ortho => Projection::Perspective,
                Projection::Perspective => Projection::Ortho,
            };
        }
    }
}
