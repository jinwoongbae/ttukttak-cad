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
            let done = self.sheets.show(ui, &mut self.s);
            if done.deleted {
                // The views kept by sheet index shift with it.
                self.follow_space();
                self.space_cams.retain(|s, _| s.is_none());
            }
            let to = done.to;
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
