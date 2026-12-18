//! Picking a colour: the standard ones and the full index.

use crate::entities::drawing::model::Color;
use crate::shared::ui::theme;
use eframe::egui::{self, Color32, Sense, Stroke, StrokeKind, vec2};

/// Standard colours offered in the colour pickers.
pub const STD_COLORS: &[(u8, &str)] = &[(1, "빨강"), (2, "노랑"), (3, "초록"), (4, "하늘"), (5, "파랑"), (6, "자홍"), (7, "흰색"), (8, "회색"), (9, "밝은 회색")];

pub fn swatch(ui: &mut egui::Ui, c: Color) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
    let rgb = c.rgb();
    ui.painter().rect_filled(r, 3.0, Color32::from_rgb(rgb.0, rgb.1, rgb.2));
    ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Inside);
    resp
}

/// Colour swatch that opens a palette; returns the picked colour.
pub fn color_button(ui: &mut egui::Ui, c: Color, _small: bool) -> Option<Color> {
    let resp = swatch(ui, c).on_hover_text("색상 바꾸기");
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&resp).show(|ui| {
        ui.label(egui::RichText::new("표준 색상").small().color(theme::TEXT_DIM));
        ui.horizontal(|ui| {
            for (i, name) in STD_COLORS {
                if swatch(ui, Color::Aci(*i)).on_hover_text(*name).clicked() {
                    picked = Some(Color::Aci(*i));
                }
            }
        });
        ui.add_space(4.0);
        ui.label(egui::RichText::new("색상표").small().color(theme::TEXT_DIM));
        egui::Grid::new("aci_grid").spacing([2.0, 2.0]).show(ui, |ui| {
            // Full-saturation shades, 24 hues across, 5 brightness rows.
            for shade in 0..5u8 {
                for hue in 0..24u8 {
                    let i = 10 + hue * 10 + shade * 2;
                    if swatch(ui, Color::Aci(i)).on_hover_text(format!("색상 {i}")).clicked() {
                        picked = Some(Color::Aci(i));
                    }
                }
                ui.end_row();
            }
        });
        if picked.is_some() {
            ui.close();
        }
    });
    picked
}
