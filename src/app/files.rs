//! Files: opening, saving, R12 export, and the questions around them.

use super::*;

impl App {
    pub(super) fn open_path(&mut self, path: &Path) {
        crate::entities::drawing::text::set_drawing_dir(path.parent());
        let result = crate::entities::drawing::api::dwg::load_path(path);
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
        if self.s.modified || self.s.block_edit_changed() {
            self.pending = Some(what);
        } else {
            self.do_pending(what);
        }
    }

    pub(super) fn do_pending(&mut self, what: Pending) {
        match what {
            Pending::New => {
                self.space_cams.clear();
                self.cam_space = None;
                self.s.set_document(Document::default(), None);
                self.report = LoadReport::default();
                self.camera = Camera { view_height: 400.0, ..Camera::default() };
                self.s.info("새 도면");
            }
            Pending::Open => {
                if let Some(p) = rfd::FileDialog::new().add_filter("도면 (DXF, DWG)", &["dxf", "dwg"]).add_filter("DXF", &["dxf"]).add_filter("DWG", &["dwg"]).pick_file() {
                    self.open_path(&p);
                }
            }
            Pending::OpenPath(p) => self.open_path(&p),
            Pending::Close => self.close_confirmed = true,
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
        // DWG is read only: a drawing opened from one is saved as DXF.
        let from_dwg = self.s.path.as_deref().is_some_and(crate::entities::drawing::api::dwg::is_dwg);
        let path = match (&self.s.path, save_as || lossy || from_dwg) {
            (Some(p), false) => Some(p.clone()),
            _ => {
                if from_dwg && !save_as {
                    self.s.info("DWG로는 저장할 수 없어 DXF로 저장합니다. AutoCAD 등에서 그대로 열 수 있습니다.");
                } else if lossy && !save_as {
                    self.s.error("원본에 지원하지 않는 객체가 있어 덮어쓰지 않고 다른 이름으로 저장합니다.");
                }
                let name = self.s.path.as_ref().and_then(|p| p.file_stem()).map(|s| format!("{}.dxf", s.to_string_lossy())).unwrap_or("도면.dxf".into());
                rfd::FileDialog::new().add_filter("도면 (DXF)", &["dxf"]).set_file_name(name).save_file()
            }
        };
        let Some(path) = path else { return false };
        match std::fs::write(&path, crate::entities::drawing::api::dxf_r2000::write(&self.s.doc)) {
            Ok(()) => {
                self.s.modified = false;
                self.report = LoadReport::default();
                self.s.info(format!("저장됨: {}", path.display()));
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

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some((i, mut text)) = self.text_edit.take() {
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
                if let Some(Geom::Text(t)) = self.s.doc.entities.get(i).map(|e| &e.geom) {
                    let mut t = t.clone();
                    let multi = text.contains('\n');
                    t.text = text.trim_end_matches('\n').to_string();
                    t.mtext |= multi;
                    self.s.apply(vec![Op::Set(i, Geom::Text(t))]);
                }
            } else if keep {
                self.text_edit = Some((i, text));
            }
        }
        if let Some(what) = self.pending.clone() {
            let mut choice: Option<u8> = None;
            egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading("저장하지 않은 변경 사항");
                ui.add_space(6.0);
                ui.label("현재 도면의 변경 사항을 저장할까요?");
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.add(egui::Button::new("저장").fill(theme::ACCENT_DIM)).clicked() {
                        choice = Some(0);
                    }
                    if ui.button("저장 안 함").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("취소").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                        choice = Some(2);
                    }
                });
            });
            match choice {
                Some(0) => {
                    self.pending = None;
                    if self.save(false) {
                        self.do_pending(what);
                    }
                }
                Some(1) => {
                    self.pending = None;
                    self.s.modified = false;
                    self.do_pending(what);
                }
                Some(_) => self.pending = None,
                None => {}
            }
        }
        if let Some((name, why)) = &self.open_error {
            let mut ok = false;
            egui::Modal::new(egui::Id::unique("open_error")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading("도면을 열 수 없습니다");
                ui.add_space(6.0);
                ui.label(egui::RichText::new(name).strong());
                ui.add_space(4.0);
                ui.label(why);
                ui.add_space(12.0);
                ok = ui.add(egui::Button::new("확인").fill(theme::ACCENT_DIM)).clicked() || ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
            });
            if ok {
                self.open_error = None;
            }
        }
        if self.show_help {
            egui::Window::new("명령과 단축키").collapsible(false).resizable(false).open(&mut self.show_help).show(ctx, |ui| {
                egui::Grid::new("help").num_columns(2).spacing([24.0, 5.0]).striped(true).show(ui, |ui| {
                    let rows: &[(&str, &str)] = &[
                        ("선 / 폴리선 / 원 / 호", "L · PL · C · A"),
                        ("사각형 / 점", "REC · PO"),
                        ("구성선 / 광선", "XL (H 수평, V 수직) · RAY"),
                        ("이동 / 복사 / 회전", "M · CO · RO"),
                        ("축척 / 대칭 / 간격띄우기", "SC · MI · O"),
                        ("자르기 / 연장", "TR · EX"),
                        ("모깎기 / 모따기", "F · CHA (R, D로 값 지정)"),
                        ("문자 / 문자 편집", "DT · 더블클릭"),
                        ("타원 / 해치", "EL · H (P 패턴, S 축척, A 각도)"),
                        ("선형 / 정렬 / 각도 치수", "DLI · DAL · DAN"),
                        ("반지름 / 지름 치수", "DRA · DDI"),
                        ("블록 만들기 / 삽입 / 분해", "B · I · X"),
                        ("블록 편집 / 닫기", "BE · 블록 더블클릭 / BC"),
                        ("속성 정의", "ATT (태그, 프롬프트, 기본값, 위치)"),
                        ("블록 기준점 바꾸기 (블록 편집기 안)", "BASE"),
                        ("가림 영역", "WIPEOUT · WO (점을 찍고 Enter)"),
                        ("기하 공차", "TOL (기호 → 공차 → 데이텀 → 위치)"),
                        ("이미지 붙이기", "IMAGEATTACH · IM (파일 → 삽입점 → 폭)"),
                        ("지우기", "E · Delete"),
                        ("3D 상자 / 돌출", "BOX · EXT"),
                        ("합집합 / 차집합 / 교집합", "UNI · SU (남길 것 → 뺄 것) · IN"),
                        ("좌표 입력", "100,50  ·  @30,0  ·  @50<45"),
                        ("거리 직접 입력", "커서 방향으로 숫자 입력"),
                        ("확인 / 반복", "Enter · Space · 오른쪽 클릭"),
                        ("취소", "Esc"),
                        ("실행 취소 / 다시 실행", "Ctrl+Z · Ctrl+Y"),
                        ("모두 선택", "Ctrl+A"),
                        ("창 선택 / 교차 선택", "왼→오 드래그 · 오→왼 드래그"),
                        ("선택 해제", "Shift+클릭"),
                        ("그립 편집", "선택 후 파란 점 클릭"),
                        ("확대 / 축소", "마우스 휠"),
                        ("이동 (팬)", "가운데 버튼 드래그"),
                        ("회전 (궤도)", "오른쪽 드래그 · Shift+가운데 드래그"),
                        ("전체 보기", "Z · Home · 가운데 더블클릭"),
                        ("객체 스냅 / 그리드 / 직교", "F3 · F7 · F8"),
                    ];
                    for (a, b) in rows {
                        ui.label(*a);
                        ui.label(egui::RichText::new(*b).color(theme::ACCENT));
                        ui.end_row();
                    }
                });
            });
        }
    }
}
