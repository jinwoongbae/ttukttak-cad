//! Small pieces the screen is built from: menu items, ribbon groups,
//! buttons, section titles, toggles, tooltips.

use crate::shared::ui::icons::{self, Icon};
use crate::shared::ui::theme;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

pub fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str) -> bool {
    let r = ui.add(egui::Button::new(label).shortcut_text(shortcut).min_size(vec2(200.0, 0.0)));
    if r.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

pub fn ribbon_group(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let row = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 1.0;
            add(ui);
        });
        let (r, _) = ui.allocate_exact_size(vec2(row.response.rect.width(), 16.0), Sense::hover());
        ui.painter().text(r.center(), Align2::CENTER_CENTER, title, FontId::proportional(11.0), theme::TEXT_DIM);
    });
    ui.add_space(4.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 60.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, theme::BORDER));
    ui.add_space(4.0);
}

pub fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, tip: &str) -> egui::Response {
    let size = vec2(48.0, 46.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, 5.0, theme::ACCENT_DIM);
        p.rect_stroke(rect, 5.0, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_filled(rect, 5.0, Color32::from_rgb(50, 55, 63));
    }
    let col = if active { Color32::WHITE } else if resp.hovered() { Color32::from_rgb(235, 240, 248) } else { theme::TEXT };
    let ir = Rect::from_center_size(pos2(rect.center().x, rect.top() + 16.0), vec2(22.0, 22.0));
    icons::paint(p, ir, icon, col);
    p.text(pos2(rect.center().x, rect.bottom() - 9.0), Align2::CENTER_CENTER, label, FontId::proportional(11.0), if active { Color32::WHITE } else { theme::TEXT_DIM });
    resp.on_hover_text(tip)
}

pub fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(56, 61, 70));
    }
    icons::paint(ui.painter(), rect.shrink(4.0), icon, if resp.hovered() { Color32::WHITE } else { theme::TEXT });
    resp.on_hover_text(tip)
}

pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).small().strong().color(theme::TEXT_DIM));
    ui.add_space(2.0);
}

pub fn chip(ui: &mut egui::Ui, on: &mut bool, label: &str, key: &str) {
    let text = egui::RichText::new(label).size(12.0).color(if *on { Color32::WHITE } else { theme::TEXT_DIM });
    let r = ui.add(egui::Button::new(text).fill(if *on { theme::ACCENT_DIM } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, if *on { theme::ACCENT } else { theme::BORDER })).corner_radius(10));
    if r.on_hover_text(format!("{label} 켜기/끄기 ({key})")).clicked() {
        *on = !*on;
    }
}

pub fn tooltip_box(p: &egui::Painter, at: Pos2, text: &str, color: Color32) {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), color);
    let r = Rect::from_min_size(at, galley.size() + vec2(10.0, 6.0));
    p.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(22, 25, 30, 235));
    p.rect_stroke(r, 4.0, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
    p.galley(at + vec2(5.0, 3.0), galley, color);
}
