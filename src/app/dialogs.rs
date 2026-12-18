//! Windows over the drawing: changing a text's words, "save changes?",
//! a file that would not open, the command list.

use super::*;

impl App {
    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        self.text_edit.show(ctx, &mut self.s);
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
