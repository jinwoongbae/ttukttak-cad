//! The layer list on the left.

use crate::entities::session::Session;
use crate::shared::ui::icons::Icon;
use crate::shared::ui::theme;
use eframe::egui::{self, Sense, Stroke, vec2};
use crate::entities::drawing::ui::color::*;
use crate::entities::drawing::ui::linetype::*;
use crate::shared::ui::controls::*;

#[derive(Default)]
pub struct LayerPanel {
    /// The layer being renamed and the name typed so far.
    renaming: Option<(usize, String)>,
}

impl LayerPanel {
    /// A layer name is being typed (keys are not commands then).
    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    /// The layers: on/off, colour, line type, current, renaming, adding.
    pub fn show(&mut self, ui: &mut egui::Ui, s: &mut Session) {
        let renaming = &mut self.renaming;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("레이어").font(theme::title_font(15.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Plus, "새 레이어").clicked() {
                    let name = s.doc.new_layer_name();
                    s.edit_doc(None, |d| {
                        let i = d.layer_index(&name);
                        d.current_layer = i;
                    });
                }
            });
        });
        ui.add_space(2.0);
        ui.separator();
        let mut counts = vec![0usize; s.doc.layers.len()];
        for e in s.doc.all_entities() {
            if let Some(c) = counts.get_mut(e.layer) {
                *c += 1;
            }
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for i in 0..s.doc.layers.len() {
                let layer = s.doc.layers[i].clone();
                let current = s.doc.current_layer == i;
                let row = ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    // Current-layer marker.
                    let (r, resp) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::click());
                    let p = ui.painter();
                    if current {
                        p.circle_filled(r.center(), 4.5, theme::ACCENT);
                    } else {
                        p.circle_stroke(r.center(), 4.0, Stroke::new(1.0, if resp.hovered() { theme::TEXT } else { theme::BORDER }));
                    }
                    if resp.on_hover_text("현재 레이어로 설정").clicked() && !current {
                        s.edit_doc(None, |d| d.current_layer = i);
                    }
                    let eye = if layer.visible { Icon::Eye } else { Icon::EyeOff };
                    if icon_button(ui, eye, if layer.visible { "숨기기" } else { "보이기" }).clicked() {
                        s.edit_doc(None, |d| d.layers[i].visible = !d.layers[i].visible);
                        s.clear_selection();
                    }
                    if let Some(c) = color_button(ui, layer.color, false) {
                        s.edit_doc(None, |d| d.layers[i].color = c);
                    }
                    if let Some(lt) = linetype_button(ui, &s.doc, &layer.linetype) {
                        s.edit_doc(None, |d| {
                            d.ensure_linetype(&lt);
                            d.layers[i].linetype = if crate::entities::drawing::linetype::is_continuous(&lt) { String::new() } else { lt };
                        });
                    }
                    let this_one = matches!(&*renaming, Some((j, _)) if *j == i);
                    if this_one {
                        let (_, text) = renaming.as_mut().unwrap();
                        let r = ui.add(egui::TextEdit::singleline(text).desired_width(110.0));
                        r.request_focus();
                        if r.lost_focus() {
                            let new = text.trim().to_string();
                            *renaming = None;
                            if !new.is_empty() && !s.doc.layers.iter().any(|l| l.name == new) && i != 0 {
                                s.edit_doc(None, |d| d.layers[i].name = new);
                            }
                        }
                    } else {
                        let text = egui::RichText::new(&layer.name).color(if layer.visible { theme::TEXT } else { theme::TEXT_DIM });
                        let r = ui.add(egui::Label::new(if current { text.strong() } else { text }).sense(Sense::click()).truncate());
                        if r.double_clicked() && i != 0 {
                            *renaming = Some((i, layer.name.clone()));
                        }
                        r.on_hover_text(if i == 0 { "레이어 0은 이름을 바꿀 수 없습니다" } else { "두 번 클릭해 이름 바꾸기" });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(counts[i].to_string()).small().color(theme::TEXT_DIM));
                    });
                });
                if current {
                    let r = row.response.rect.expand2(vec2(4.0, 1.0));
                    ui.painter().rect_filled(r, 4.0, theme::ACCENT.gamma_multiply(0.10));
                }
            }
        });
    }
}
