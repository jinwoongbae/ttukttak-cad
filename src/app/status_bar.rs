//! The bar at the bottom: coordinates, drawing aids, model and sheets.

use super::*;

impl App {
    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let c = self.cursor.unwrap_or(DVec3::ZERO);
            ui.label(egui::RichText::new(format!("{:>12}  {:>12}  {:>10}", fmt4(c.x), fmt4(c.y), fmt4(c.z))).monospace().color(theme::TEXT_DIM));
            ui.separator();
            chip(ui, &mut self.grid, "그리드", "F7");
            chip(ui, &mut self.ortho, "직교", "F8");
            chip(ui, &mut self.osnap, "객체 스냅", "F3");
            ui.separator();
            let l = &self.s.doc.layers[self.s.doc.current_layer];
            swatch(ui, l.color);
            ui.label(egui::RichText::new(&l.name).color(theme::TEXT));
            // Model space and the drawing's sheets.
            ui.separator();
            let mut to = None;
            let (mut rename, mut delete) = (None, None);
            let space = self.s.doc.space;
            if ui.selectable_label(space.is_none(), "모형").on_hover_text("모형 공간").clicked() {
                to = Some(None);
            }
            for (k, l) in self.s.doc.layouts.iter().enumerate() {
                if let Some((j, text)) = &mut self.renaming_layout
                    && *j == k
                {
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(80.0));
                    r.request_focus();
                    if r.lost_focus() {
                        rename = Some((k, text.clone()));
                    }
                    continue;
                }
                let r = ui.selectable_label(space == Some(k), &l.name).on_hover_text("배치 (도면 공간) · 두 번 클릭해 이름 바꾸기, 오른쪽 클릭으로 메뉴");
                if r.clicked() {
                    to = Some(Some(k));
                }
                if r.double_clicked() {
                    self.renaming_layout = Some((k, l.name.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("이름 바꾸기").clicked() {
                        self.renaming_layout = Some((k, l.name.clone()));
                        ui.close();
                    }
                    if ui.button("배치 지우기").clicked() {
                        delete = Some(k);
                        ui.close();
                    }
                });
            }
            if ui.small_button("+").on_hover_text("새 배치").clicked() {
                let k = self.s.add_layout();
                to = Some(Some(k));
            }
            if space.is_some() && ui.small_button("뷰포트").on_hover_text("뷰포트 만들기 (MVIEW): 두 구석점을 지정하면 모형 전체가 들어갑니다").clicked() {
                self.s.start("MVIEW");
            }
            if let Some((k, name)) = rename {
                self.renaming_layout = None;
                self.s.rename_layout(k, &name);
            }
            if let Some(k) = delete {
                self.s.delete_layout(k);
                // The views kept by sheet index shift with it.
                self.follow_space();
                self.space_cams.retain(|s, _| s.is_none());
            }
            if let Some(to) = to {
                self.switch_space(to);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let proj = if self.camera.projection == Projection::Perspective { "원근" } else { "평행" };
                ui.label(egui::RichText::new(format!("{proj} · 객체 {}", self.s.doc.entities.len())).color(theme::TEXT_DIM));
            });
        });
    }
}
