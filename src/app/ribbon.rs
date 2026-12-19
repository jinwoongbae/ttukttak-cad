//! The menu bar and the ribbon of tools.

use super::*;

impl App {
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui, now: f64) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("파일", |ui| {
                if menu_item(ui, "새로 만들기", "Ctrl+N") {
                    self.request(Pending::New);
                }
                if menu_item(ui, "열기…", "Ctrl+O") {
                    self.request(Pending::Open);
                }
                if menu_item(ui, "이 탭 닫기", "Ctrl+W") {
                    self.close_tab(self.cur);
                }
                ui.separator();
                if menu_item(ui, "저장", "Ctrl+S") {
                    self.save(false);
                }
                if menu_item(ui, "다른 이름으로 저장…", "Ctrl+Shift+S") {
                    self.save(true);
                }
                if menu_item(ui, "R12 DXF로 내보내기…", "") {
                    self.export_r12();
                }
                ui.separator();
                if menu_item(ui, "끝내기", "Alt+F4") {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("편집", |ui| {
                if menu_item(ui, "실행 취소", "Ctrl+Z") {
                    self.s.undo();
                }
                if menu_item(ui, "다시 실행", "Ctrl+Y") {
                    self.s.redo();
                }
                ui.separator();
                if menu_item(ui, "모두 선택", "Ctrl+A") {
                    self.s.select_all();
                }
                if menu_item(ui, "지우기", "Delete") {
                    self.s.erase_selection();
                }
            });
            ui.menu_button("보기", |ui| {
                for (label, v, key) in [("위", StdView::Top, "TOP"), ("앞", StdView::Front, "FRONT"), ("오른쪽", StdView::Right, "RIGHT"), ("등각", StdView::Iso, "ISO")] {
                    if menu_item(ui, label, key) {
                        self.set_view(v, now);
                    }
                }
                ui.separator();
                if menu_item(ui, "전체 보기", "Z / Home") {
                    self.zoom_extents(now);
                }
                let persp = self.camera.projection == Projection::Perspective;
                if ui.selectable_label(persp, "원근 투영").clicked() {
                    self.camera.projection = if persp { Projection::Ortho } else { Projection::Perspective };
                    ui.close();
                }
                ui.separator();
                ui.checkbox(&mut self.grid, "그리드  F7");
            });
            for (title, tools) in [("그리기", DRAW), ("주석", ANNOTATE), ("블록", BLOCKS), ("수정", MODIFY), ("3D", SOLID)] {
                ui.menu_button(title, |ui| {
                    for tool in tools {
                        if menu_item(ui, tool.label, tool.key) {
                            self.run(tool.cmd);
                        }
                    }
                });
            }
            ui.menu_button("도움말", |ui| {
                if ui.button("명령과 단축키").clicked() {
                    self.show_help = true;
                    ui.close();
                }
            });
        });
    }

    pub(super) fn ribbon(&mut self, ui: &mut egui::Ui, now: f64) {
        let active = self.s.active_name();
        ui.add_space(4.0);
        // Narrow windows scroll the ribbon sideways instead of cutting it off.
        egui::ScrollArea::horizontal().scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let mut clicked: Option<&'static str> = None;
            let mut file_action: Option<u8> = None;
            ribbon_group(ui, "파일", |ui| {
                for (k, icon, label) in [(0u8, Icon::New, "새로"), (1, Icon::Open, "열기"), (2, Icon::Save, "저장")] {
                    if tool_button(ui, icon, label, false, label).clicked() {
                        file_action = Some(k);
                    }
                }
            });
            ribbon_group(ui, "그리기", |ui| {
                for tool in DRAW {
                    if tool_button(ui, tool.icon, tool.label, is_active(active, tool.label), &format!("{} ({})", tool.label, tool.key)).clicked() {
                        clicked = Some(tool.cmd);
                    }
                }
            });
            ribbon_group(ui, "주석", |ui| {
                for tool in ANNOTATE {
                    if tool_button(ui, tool.icon, tool.label, is_active(active, tool.label), &format!("{} ({})", tool.label, tool.key)).clicked() {
                        clicked = Some(tool.cmd);
                    }
                }
            });
            ribbon_group(ui, "블록", |ui| {
                for tool in BLOCKS {
                    if tool_button(ui, tool.icon, tool.label, is_active(active, tool.label), &format!("블록 {} ({})", tool.label, tool.key)).clicked() {
                        clicked = Some(tool.cmd);
                    }
                }
            });
            ribbon_group(ui, "수정", |ui| {
                for tool in MODIFY {
                    if tool_button(ui, tool.icon, tool.label, is_active(active, tool.label), &format!("{} ({})", tool.label, tool.key)).clicked() {
                        clicked = Some(tool.cmd);
                    }
                }
            });
            ribbon_group(ui, "3D", |ui| {
                for tool in SOLID {
                    if tool_button(ui, tool.icon, tool.label, is_active(active, tool.label), &format!("{} ({})", tool.label, tool.key)).clicked() {
                        clicked = Some(tool.cmd);
                    }
                }
            });
            let mut view: Option<Option<StdView>> = None;
            ribbon_group(ui, "보기", |ui| {
                for (icon, label, v) in [(Icon::ViewTop, "위", StdView::Top), (Icon::ViewFront, "앞", StdView::Front), (Icon::ViewRight, "오른쪽", StdView::Right), (Icon::ViewIso, "등각", StdView::Iso)] {
                    if tool_button(ui, icon, label, false, &format!("{label} 보기")).clicked() {
                        view = Some(Some(v));
                    }
                }
                if tool_button(ui, Icon::Fit, "전체", false, "전체 보기 (Z)").clicked() {
                    view = Some(None);
                }
            });
            ribbon_group(ui, "기록", |ui| {
                if tool_button(ui, Icon::Undo, "취소", false, "실행 취소 (Ctrl+Z)").clicked() {
                    self.s.undo();
                }
                if tool_button(ui, Icon::Redo, "다시", false, "다시 실행 (Ctrl+Y)").clicked() {
                    self.s.redo();
                }
            });
            if let Some(c) = clicked {
                self.run(c);
            }
            match file_action {
                Some(0) => self.request(Pending::New),
                Some(1) => self.request(Pending::Open),
                Some(2) => {
                    self.save(false);
                }
                _ => {}
            }
            match view {
                Some(Some(v)) => self.set_view(v, now),
                Some(None) => self.zoom_extents(now),
                None => {}
            }
        }));
        ui.add_space(2.0);
    }
}

struct Tool {
    icon: Icon,
    label: &'static str,
    cmd: &'static str,
    key: &'static str,
}

const fn t(icon: Icon, label: &'static str, cmd: &'static str, key: &'static str) -> Tool {
    Tool { icon, label, cmd, key }
}

const DRAW: &[Tool] = &[
    t(Icon::Line, "선", "LINE", "L"),
    t(Icon::XLine, "구성선", "XLINE", "XL"),
    t(Icon::Polyline, "폴리선", "PLINE", "PL"),
    t(Icon::Circle, "원", "CIRCLE", "C"),
    t(Icon::Arc, "호", "ARC", "A"),
    t(Icon::Rect, "사각형", "RECTANG", "REC"),
    t(Icon::Point, "점", "POINT", "PO"),
    t(Icon::Ellipse, "타원", "ELLIPSE", "EL"),
    t(Icon::Hatch, "해치", "HATCH", "H"),
    t(Icon::Wipeout, "가림", "WIPEOUT", "WO"),
    t(Icon::Image, "이미지", "IMAGEATTACH", "IM"),
];

const ANNOTATE: &[Tool] = &[
    t(Icon::Text, "문자", "TEXT", "DT"),
    t(Icon::DimLinear, "선형", "DIMLINEAR", "DLI"),
    t(Icon::DimAligned, "정렬", "DIMALIGNED", "DAL"),
    t(Icon::DimAngular, "각도", "DIMANGULAR", "DAN"),
    t(Icon::DimRadius, "반지름", "DIMRADIUS", "DRA"),
    t(Icon::DimDiameter, "지름", "DIMDIAMETER", "DDI"),
    t(Icon::Tolerance, "공차", "TOLERANCE", "TOL"),
];

const BLOCKS: &[Tool] = &[
    t(Icon::Block, "만들기", "BLOCK", "B"),
    t(Icon::InsertBlock, "삽입", "INSERT", "I"),
    t(Icon::Explode, "분해", "EXPLODE", "X"),
    t(Icon::BlockEdit, "편집", "BEDIT", "BE"),
    t(Icon::AttDef, "속성", "ATTDEF", "ATT"),
];

const MODIFY: &[Tool] = &[
    t(Icon::Move, "이동", "MOVE", "M"),
    t(Icon::Copy, "복사", "COPY", "CO"),
    t(Icon::Rotate, "회전", "ROTATE", "RO"),
    t(Icon::Scale, "축척", "SCALE", "SC"),
    t(Icon::Mirror, "대칭", "MIRROR", "MI"),
    t(Icon::Offset, "간격띄우기", "OFFSET", "O"),
    t(Icon::Trim, "자르기", "TRIM", "TR"),
    t(Icon::Extend, "연장", "EXTEND", "EX"),
    t(Icon::Fillet, "모깎기", "FILLET", "F"),
    t(Icon::Chamfer, "모따기", "CHAMFER", "CHA"),
    t(Icon::Erase, "지우기", "ERASE", "E"),
];

const SOLID: &[Tool] = &[
    t(Icon::Box, "상자", "BOX", "BOX"),
    t(Icon::Extrude, "돌출", "EXTRUDE", "EXT"),
    t(Icon::Union, "합집합", "UNION", "UNI"),
    t(Icon::Subtract, "차집합", "SUBTRACT", "SU"),
    t(Icon::Intersect, "교집합", "INTERSECT", "IN"),
];

/// Whether the running command belongs to a ribbon button
/// ("선형 치수" runs under the button "선형").
fn is_active(active: Option<&str>, label: &str) -> bool {
    active.is_some_and(|a| a == label || a.strip_suffix(" 치수") == Some(label) || (a == "블록" && label == "만들기"))
}
