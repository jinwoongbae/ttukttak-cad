//! The block editor's bar.

use eframe::egui::{self, Align2, Color32, Rect, Stroke, vec2};

use crate::entities::session::Session;
use crate::shared::ui::theme;

/// The bar shown while a block is open: its name, save and cancel.
/// The bar over the drawing while a block is open in the block editor:
/// its name, 기준점, 저장하고 닫기, 취소. True when 기준점 was pressed.
pub fn edit_bar(ui: &mut egui::Ui, s: &mut Session, rect: Rect) -> bool {
    let Some(be) = &s.block_edit else { return false };
    let name = be.block.name.clone();
    let changed = s.block_edit_changed();
    let mut close: Option<bool> = None;
    let mut base = false;
    egui::Area::new(egui::Id::unique("block_edit_bar"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.center_top() + vec2(0.0, 8.0))
        .pivot(Align2::CENTER_TOP)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(48, 38, 24, 240))
                .stroke(Stroke::new(1.0, Color32::from_rgb(230, 170, 70)))
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("블록 편집기").font(theme::title_font(14.0)).color(Color32::from_rgb(240, 190, 100)));
                        ui.label(egui::RichText::new(&name).strong());
                        if changed {
                            ui.label(egui::RichText::new("· 변경됨").color(theme::TEXT_DIM));
                        }
                        ui.add_space(8.0);
                        if ui.button("기준점").on_hover_text("블록의 기준점 바꾸기 (BASE). 기존 삽입은 제자리에 남습니다").clicked() {
                            base = true;
                        }
                        if ui.button("저장하고 닫기").on_hover_text("블록 정의를 바꾸고 모든 삽입에 반영 (BC)").clicked() {
                            close = Some(true);
                        }
                        if ui.button("취소").on_hover_text("바꾼 내용을 버리고 닫기").clicked() {
                            close = Some(false);
                        }
                    });
                });
        });
    if let Some(save) = close {
        s.end_block_edit(save);
    }
    base
}
