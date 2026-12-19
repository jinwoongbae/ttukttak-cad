//! Files: opening, saving, R12 export, and the questions around them.

use super::*;

impl App {
    /// Another drawing given on the command line.
    pub fn open_more(&mut self, path: &Path) {
        self.open_path(path);
    }

    /// Opens a drawing in its own tab (the empty one on screen is used; a
    /// drawing already open is shown).
    pub(super) fn open_path(&mut self, path: &Path) {
        if let Some(i) = self.tab_of(path) {
            self.switch_to(i);
            self.s.info(format!("이미 열려 있습니다: {}", path.display()));
            return;
        }
        crate::entities::drawing::text::set_drawing_dir(path.parent());
        let result = crate::entities::drawing::api::dwg::load_path(path);
        if result.is_ok() && !self.untouched() {
            self.new_tab();
            crate::entities::drawing::text::set_drawing_dir(path.parent());
        }
        match result {
            Ok((doc, report)) => {
                let n = doc.entities.len();
                self.space_cams.clear();
                self.cam_space = None;
                self.s.set_document(doc, Some(path.to_path_buf()));
                self.s.info(format!("열림: {} (객체 {n}개, {})", path.display(), report.encoding));
                for (problem, m) in report.messages() {
                    if problem { self.s.error(m) } else { self.s.info(m) }
                }
                self.report = report;
                self.camera.set_view(StdView::Top);
                self.fit_pending = true;
            }
            Err(e) => {
                // Said in a dialog too: with only the line below, the drawing
                // left on screen (often the empty new one) looks like the file.
                self.s.error(format!("열기 실패: {}: {e}", path.display()));
                let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
                self.open_error = Some((name, e));
            }
        }
    }

    pub(super) fn request(&mut self, what: Pending) {
        // New and open make a tab of their own: nothing to lose.
        if matches!(what, Pending::New | Pending::Open | Pending::OpenPath(_)) {
            self.do_pending(what);
        } else if self.s.modified || self.s.block_edit_changed() {
            self.pending = Some(what);
        } else {
            self.do_pending(what);
        }
    }

    pub(super) fn do_pending(&mut self, what: Pending) {
        match what {
            Pending::New => self.new_tab(),
            Pending::Open => {
                for p in rfd::FileDialog::new().add_filter("도면 (DXF, DWG)", &["dxf", "dwg"]).add_filter("DXF", &["dxf"]).add_filter("DWG", &["dwg"]).pick_files().unwrap_or_default() {
                    self.open_path(&p);
                }
            }
            Pending::OpenPath(p) => self.open_path(&p),
            Pending::Close => self.close_confirmed = true,
            Pending::CloseTab => self.close_now(),
        }
    }

    /// Returns true if the drawing was written.
    pub(super) fn save(&mut self, save_as: bool) -> bool {
        // The drawing is set aside while a block is open: put the block
        // back first, so what is saved is what is seen.
        if self.s.block_edit.is_some() && !self.s.end_block_edit(true) {
            return false;
        }
        // A drawing that had entities we could not read would lose them if
        // written over its original file.
        let lossy = !self.report.unsupported.is_empty();
        // A DWG goes back to DWG without asking only when the ODA converter
        // is there; LibreDWG's writing is experimental, so the user chooses.
        let from_dwg = self.s.path.as_deref().is_some_and(crate::entities::drawing::api::dwg::is_dwg);
        let ask_dwg = from_dwg && crate::entities::drawing::api::dwg_write::oda().is_none();
        let path = match (&self.s.path, save_as || lossy || ask_dwg) {
            (Some(p), false) => Some(p.clone()),
            _ => {
                if ask_dwg && !save_as {
                    self.s.info("DWG(LibreDWG, 실험 기능) 또는 DXF 중 저장할 형식을 고르세요. DXF는 AutoCAD 등에서 그대로 열립니다.");
                } else if lossy && !save_as {
                    self.s.error("원본에 지원하지 않는 객체가 있어 덮어쓰지 않고 다른 이름으로 저장합니다.");
                }
                let ext = if from_dwg { "dwg" } else { "dxf" };
                let name = self.s.path.as_ref().and_then(|p| p.file_stem()).map(|s| format!("{}.{ext}", s.to_string_lossy())).unwrap_or(format!("도면.{ext}"));
                let dialog = if from_dwg {
                    rfd::FileDialog::new().add_filter("DWG 도면", &["dwg"]).add_filter("DXF 도면", &["dxf"])
                } else {
                    rfd::FileDialog::new().add_filter("DXF 도면", &["dxf"]).add_filter("DWG 도면", &["dwg"])
                };
                dialog.set_file_name(name).save_file()
            }
        };
        let Some(path) = path else { return false };
        match crate::entities::drawing::api::dwg_write::write_file(&self.s.doc, &path) {
            Ok(dwg) => {
                self.s.modified = false;
                self.report = LoadReport::default();
                match dwg {
                    Some(saved) => {
                        self.s.info(saved.message(&path));
                        if let Some(w) = saved.warning {
                            self.s.error(w);
                        }
                    }
                    None => self.s.info(format!("저장됨: {}", path.display())),
                }
                if self.s.doc.folder.is_none() {
                    self.s.doc.folder = path.parent().map(Into::into);
                }
                self.s.path = Some(path);
                true
            }
            Err(e) => {
                self.s.error(format!("저장 실패: {e}"));
                false
            }
        }
    }

    /// A copy in R12 DXF for old programs; the drawing keeps its own file.
    pub(super) fn export_r12(&mut self) {
        let name = self.s.path.as_ref().and_then(|p| p.file_stem()).map(|s| format!("{}_R12.dxf", s.to_string_lossy())).unwrap_or("도면_R12.dxf".into());
        let Some(path) = rfd::FileDialog::new().add_filter("도면 (DXF R12)", &["dxf"]).set_file_name(name).save_file() else { return };
        match std::fs::write(&path, crate::entities::drawing::api::dxf_write::write_r12(&self.s.doc)) {
            Ok(()) => self.s.info(format!("R12로 내보냄: {} (해치·치수는 블록, 타원·스플라인은 폴리선으로 바뀜)", path.display())),
            Err(e) => self.s.error(format!("내보내기 실패: {e}")),
        }
    }

}
