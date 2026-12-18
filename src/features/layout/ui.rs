//! The sheet tabs in the status bar: model space and each sheet, renaming,
//! deleting, a new sheet, a viewport on one.

use eframe::egui;

use crate::entities::session::Session;

use super::model;

#[derive(Default)]
pub struct SheetTabs {
    /// The sheet being renamed and the name typed so far.
    renaming: Option<(usize, String)>,
}

/// What the tabs did.
pub struct Done {
    /// Show model space (`Some(None)`) or a sheet.
    pub to: Option<Option<usize>>,
    /// A sheet was deleted.
    pub deleted: bool,
}

impl SheetTabs {
    pub fn show(&mut self, ui: &mut egui::Ui, s: &mut Session) -> Done {
        let mut deleted = false;
        let mut to = None;
        let (mut rename, mut delete) = (None, None);
        let space = s.doc.space;
        if ui.selectable_label(space.is_none(), "모형").on_hover_text("모형 공간").clicked() {
            to = Some(None);
        }
        for (k, l) in s.doc.layouts.iter().enumerate() {
            if let Some((j, text)) = &mut self.renaming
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
                self.renaming = Some((k, l.name.clone()));
            }
            r.context_menu(|ui| {
                if ui.button("이름 바꾸기").clicked() {
                    self.renaming = Some((k, l.name.clone()));
                    ui.close();
                }
                if ui.button("배치 지우기").clicked() {
                    delete = Some(k);
                    ui.close();
                }
            });
        }
        if ui.small_button("+").on_hover_text("새 배치").clicked() {
            let k = model::add(s);
            to = Some(Some(k));
        }
        if space.is_some() && ui.small_button("뷰포트").on_hover_text("뷰포트 만들기 (MVIEW): 두 구석점을 지정하면 모형 전체가 들어갑니다").clicked() {
            s.start("MVIEW");
        }
        if let Some((k, name)) = rename {
            self.renaming = None;
            model::rename(s, k, &name);
        }
        if let Some(k) = delete {
            model::delete(s, k);
            deleted = true;
        }
        Done { to, deleted }
    }
}
