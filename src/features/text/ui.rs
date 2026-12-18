//! Changing a text's words: the window a double click on text opens.

use eframe::egui::{self, Key};

use crate::entities::drawing::model::Geom;
use crate::entities::session::Session;
use crate::entities::session::command::Op;
use crate::shared::ui::theme;

#[derive(Default)]
pub struct TextEditor {
    /// The text object being changed and its words so far.
    editing: Option<(usize, String)>,
}

impl TextEditor {
    /// Opens the window for text object `i` with its words.
    pub fn open(&mut self, i: usize, text: String) {
        self.editing = Some((i, text));
    }

    pub fn is_open(&self) -> bool {
        self.editing.is_some()
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &mut Session) {
    if let Some((i, mut text)) = self.editing.take() {
        let mut keep = true;
        let mut ok = false;
        egui::Modal::new(egui::Id::unique("text_edit")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.label(egui::RichText::new("문자 편집").font(theme::title_font(16.0)));
            ui.add_space(6.0);
            let r = ui.add(egui::TextEdit::multiline(&mut text).desired_rows(4).desired_width(f32::INFINITY));
            if !r.has_focus() && ui.ctx().memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Ctrl+Enter: 확인 · Esc: 취소").color(theme::TEXT_DIM).size(11.5));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.button("  확인  ").clicked() || ui.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Enter)) {
                    ok = true;
                }
                if ui.button("  취소  ").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    keep = false;
                }
            });
        });
        if ok {
            if let Some(Geom::Text(t)) = s.doc.entities.get(i).map(|e| &e.geom) {
                let mut t = t.clone();
                let multi = text.contains('\n');
                t.text = text.trim_end_matches('\n').to_string();
                t.mtext |= multi;
                s.apply(vec![Op::Set(i, Geom::Text(t))]);
            }
        } else if keep {
            self.editing = Some((i, text));
        }
    }
    }
}
