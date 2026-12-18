//! Main window: menu, ribbon, layer and property panels, command line,
//! status bar and the interactive 3D viewport.

use crate::camera::{Camera, Projection, StdView};
use crate::doc::{Color, Document, EntColor, Geom};
use crate::dxf::LoadReport;
use crate::geom;
use crate::pick::{self, Projector, Snap, SnapKind};
use crate::render::{self, Viewport, WorldLine};
use crate::session::{LogKind, Session};
use crate::tools::{GripCmd, Op};
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, Modifiers, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};
use eframe::wgpu;
use glam::{DVec2, DVec3};
use std::path::{Path, PathBuf};

const APERTURE: f64 = 10.0;
const GRIP_SIZE: f32 = 8.0;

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

/// Standard colours offered in the colour pickers.
const STD_COLORS: &[(u8, &str)] = &[(1, "빨강"), (2, "노랑"), (3, "초록"), (4, "하늘"), (5, "파랑"), (6, "자홍"), (7, "흰색"), (8, "회색"), (9, "밝은 회색")];

#[derive(Clone, PartialEq)]
enum Pending {
    New,
    Open,
    /// A drawing dropped onto the window.
    OpenPath(PathBuf),
    Close,
}

pub struct App {
    s: Session,
    report: LoadReport,
    camera: Camera,
    /// Each space's view, kept while another is shown, and the space the
    /// current view belongs to.
    space_cams: std::collections::HashMap<Option<usize>, Camera>,
    cam_space: Option<usize>,
    anim: Option<(Camera, Camera, f64)>,
    viewport: Option<Viewport>,
    texture: Option<egui::TextureId>,
    uploaded: (u64, u64, f32),
    view_aspect: f64,
    fit_pending: bool,
    osnap: bool,
    ortho: bool,
    grid: bool,
    cmd_text: String,
    hover: Option<usize>,
    snap: Option<Snap>,
    cursor: Option<DVec3>,
    window_start: Option<Pos2>,
    hot_grip: Option<(usize, usize)>,
    grip_dragging: bool,
    pending: Option<Pending>,
    /// A drawing that could not be opened: its file name and why.
    open_error: Option<(String, String)>,
    close_confirmed: bool,
    show_help: bool,
    renaming: Option<(usize, String)>,
    /// A sheet tab being renamed.
    renaming_layout: Option<(usize, String)>,
    title: String,
    /// Development aid: a fixed cursor position (fractions of the
    /// viewport) used when the real pointer is elsewhere.
    demo_cursor: Option<(f32, f32)>,
    /// The drawing's view while a block is open in the block editor.
    outer_camera: Option<Camera>,
    /// Text being edited in the editor window: (entity, contents).
    text_edit: Option<(usize, String)>,
    /// `--capture`: save a frame here, then quit.
    pub capture: Option<PathBuf>,
    frames: u32,
}

impl App {
    /// `--demo <script> <fx>,<fy>`: run command-line input at start-up and
    /// pin a virtual cursor, so overlay states can be inspected.
    pub fn with_demo(mut self, script: &str, cursor: Option<(f32, f32)>) -> Self {
        if let Ok(text) = std::fs::read_to_string(script) {
            for line in text.trim_start_matches('\u{feff}').lines() {
                let line = line.trim_end_matches('\r');
                if let Some(rest) = line.strip_prefix("#select ") {
                    let items: Vec<usize> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                    self.s.select(items, false);
                } else if let Some(k) = line.strip_prefix("#sheet ").and_then(|k| k.trim().parse::<usize>().ok()) {
                    // `#sheet N`: show the N-th layout (from 1).
                    self.s.set_space(Some(k.saturating_sub(1)));
                } else if line.starts_with('#') {
                    continue;
                } else {
                    self.s.submit(line);
                }
            }
        }
        self.demo_cursor = cursor;
        self
    }

    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut app = App {
            s: Session::default(),
            report: LoadReport::default(),
            camera: Camera { view_height: 400.0, ..Camera::default() },
            space_cams: std::collections::HashMap::new(),
            cam_space: None,
            anim: None,
            viewport: None,
            texture: None,
            uploaded: (0, 0, 0.0),
            view_aspect: 1.6,
            fit_pending: false,
            osnap: true,
            ortho: false,
            grid: true,
            cmd_text: String::new(),
            hover: None,
            snap: None,
            cursor: None,
            window_start: None,
            hot_grip: None,
            grip_dragging: false,
            pending: None,
            open_error: None,
            close_confirmed: false,
            show_help: false,
            renaming: None,
            renaming_layout: None,
            title: String::new(),
            demo_cursor: None,
            outer_camera: None,
            text_edit: None,
            capture: None,
            frames: 0,
        };
        app.s.info("뚝딱캐드에 오신 것을 환영합니다. 명령을 입력하거나 위의 도구를 누르세요. (예: L = 선, C = 원)");
        if let Some(p) = open {
            app.open_path(&p);
        }
        app
    }

    // --- files ---------------------------------------------------------------

    fn open_path(&mut self, path: &Path) {
        crate::text::set_drawing_dir(path.parent());
        let result = crate::dwg::load_path(path);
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

    fn request(&mut self, what: Pending) {
        if self.s.modified || self.s.block_edit_changed() {
            self.pending = Some(what);
        } else {
            self.do_pending(what);
        }
    }

    fn do_pending(&mut self, what: Pending) {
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
    fn save(&mut self, save_as: bool) -> bool {
        // The drawing is set aside while a block is open: put the block
        // back first, so what is saved is what is seen.
        if self.s.block_edit.is_some() && !self.s.end_block_edit(true) {
            return false;
        }
        // A drawing that had entities we could not read would lose them if
        // written over its original file.
        let lossy = !self.report.unsupported.is_empty();
        // DWG is read only: a drawing opened from one is saved as DXF.
        let from_dwg = self.s.path.as_deref().is_some_and(crate::dwg::is_dwg);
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
        match std::fs::write(&path, crate::dxf_r2000::write(&self.s.doc)) {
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
    fn export_r12(&mut self) {
        let name = self.s.path.as_ref().and_then(|p| p.file_stem()).map(|s| format!("{}_R12.dxf", s.to_string_lossy())).unwrap_or("도면_R12.dxf".into());
        let Some(path) = rfd::FileDialog::new().add_filter("도면 (DXF R12)", &["dxf"]).set_file_name(name).save_file() else { return };
        match std::fs::write(&path, crate::dxf_write::write_r12(&self.s.doc)) {
            Ok(()) => self.s.info(format!("R12로 내보냄: {} (해치·치수는 블록, 타원·스플라인은 폴리선으로 바뀜)", path.display())),
            Err(e) => self.s.error(format!("내보내기 실패: {e}")),
        }
    }

    // --- view ----------------------------------------------------------------

    fn animate_to(&mut self, to: Camera, now: f64) {
        self.anim = Some((self.camera.clone(), to, now));
    }

    fn fitted(&self, mut cam: Camera) -> Camera {
        if let Some((lo, hi)) = self.s.doc.bounds() {
            cam.fit(lo, hi, self.view_aspect);
        }
        cam
    }

    fn set_view(&mut self, v: StdView, now: f64) {
        let mut to = self.camera.clone();
        to.set_view(v);
        let to = self.fitted(to);
        self.animate_to(to, now);
    }

    fn zoom_extents(&mut self, now: f64) {
        let to = self.fitted(self.camera.clone());
        self.animate_to(to, now);
    }

    /// Working plane normal for the current view: world XY unless the view
    /// looks along it, then the nearest vertical world plane.
    fn work_normal(&self) -> DVec3 {
        let b = self.camera.back();
        if b.z.abs() > 0.25 {
            DVec3::Z
        } else if b.x.abs() > b.y.abs() {
            DVec3::X * b.x.signum()
        } else {
            DVec3::Y * b.y.signum()
        }
    }

    fn run(&mut self, cmd: &str) {
        self.cmd_text.clear();
        // Images: pick the file in a dialog, then place it.
        if crate::tools::by_name(cmd).is_some_and(|c| c.name() == "이미지") {
            let Some(p) = rfd::FileDialog::new().add_filter("이미지", &["png", "jpg", "jpeg", "bmp", "tif", "tiff", "gif"]).pick_file() else { return };
            self.s.start(cmd);
            self.s.submit(&p.to_string_lossy());
            return;
        }
        self.s.start(cmd);
    }

    /// Text typed into the command line.
    fn submit(&mut self, text: &str, now: f64) {
        if self.s.wants_text() {
            self.s.submit(text);
            return;
        }
        let t = text.trim();
        if self.s.cmd.is_none() {
            let view = match t.to_uppercase().as_str() {
                "Z" | "ZE" | "ZOOM" | "전체보기" => Some(None),
                "TOP" | "위" => Some(Some(StdView::Top)),
                "FRONT" | "앞" => Some(Some(StdView::Front)),
                "RIGHT" | "오른쪽" => Some(Some(StdView::Right)),
                "ISO" | "등각" => Some(Some(StdView::Iso)),
                _ => None,
            };
            if let Some(v) = view {
                match v {
                    Some(v) => self.set_view(v, now),
                    None => self.zoom_extents(now),
                }
                return;
            }
            // Typed image commands also get the file dialog.
            if crate::tools::by_name(t).is_some_and(|c| c.name() == "이미지") {
                self.run(t);
                return;
            }
        }
        self.s.submit(t);
    }

    // --- top: menu + ribbon ----------------------------------------------------

    fn menu_bar(&mut self, ui: &mut egui::Ui, now: f64) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("파일", |ui| {
                if menu_item(ui, "새로 만들기", "Ctrl+N") {
                    self.request(Pending::New);
                }
                if menu_item(ui, "열기…", "Ctrl+O") {
                    self.request(Pending::Open);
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

    fn ribbon(&mut self, ui: &mut egui::Ui, now: f64) {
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

    // --- side panels -----------------------------------------------------------

    fn layer_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("레이어").font(theme::title_font(15.0)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, Icon::Plus, "새 레이어").clicked() {
                    let name = self.s.doc.new_layer_name();
                    self.s.edit_doc(None, |d| {
                        let i = d.layer_index(&name);
                        d.current_layer = i;
                    });
                }
            });
        });
        ui.add_space(2.0);
        ui.separator();
        let mut counts = vec![0usize; self.s.doc.layers.len()];
        for e in self.s.doc.all_entities() {
            if let Some(c) = counts.get_mut(e.layer) {
                *c += 1;
            }
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for i in 0..self.s.doc.layers.len() {
                let layer = self.s.doc.layers[i].clone();
                let current = self.s.doc.current_layer == i;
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
                        self.s.edit_doc(None, |d| d.current_layer = i);
                    }
                    let eye = if layer.visible { Icon::Eye } else { Icon::EyeOff };
                    if icon_button(ui, eye, if layer.visible { "숨기기" } else { "보이기" }).clicked() {
                        self.s.edit_doc(None, |d| d.layers[i].visible = !d.layers[i].visible);
                        self.s.clear_selection();
                    }
                    if let Some(c) = color_button(ui, layer.color, false) {
                        self.s.edit_doc(None, |d| d.layers[i].color = c);
                    }
                    if let Some(lt) = linetype_button(ui, &self.s.doc, &layer.linetype) {
                        self.s.edit_doc(None, |d| {
                            d.ensure_linetype(&lt);
                            d.layers[i].linetype = if crate::linetype::is_continuous(&lt) { String::new() } else { lt };
                        });
                    }
                    let renaming = matches!(&self.renaming, Some((j, _)) if *j == i);
                    if renaming {
                        let (_, text) = self.renaming.as_mut().unwrap();
                        let r = ui.add(egui::TextEdit::singleline(text).desired_width(110.0));
                        r.request_focus();
                        if r.lost_focus() {
                            let new = text.trim().to_string();
                            self.renaming = None;
                            if !new.is_empty() && !self.s.doc.layers.iter().any(|l| l.name == new) && i != 0 {
                                self.s.edit_doc(None, |d| d.layers[i].name = new);
                            }
                        }
                    } else {
                        let text = egui::RichText::new(&layer.name).color(if layer.visible { theme::TEXT } else { theme::TEXT_DIM });
                        let r = ui.add(egui::Label::new(if current { text.strong() } else { text }).sense(Sense::click()).truncate());
                        if r.double_clicked() && i != 0 {
                            self.renaming = Some((i, layer.name.clone()));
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

    fn properties_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.label(egui::RichText::new("속성").font(theme::title_font(15.0)));
        ui.add_space(2.0);
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if self.s.sel.is_empty() {
                ui.label(egui::RichText::new("선택된 객체 없음").color(theme::TEXT_DIM));
                ui.add_space(8.0);
                section(ui, "도면");
                egui::Grid::new("doc_props").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                    ui.label("현재 레이어");
                    let cur = self.s.doc.current_layer;
                    let mut chosen = cur;
                    egui::ComboBox::from_id_salt("cur_layer")
                        .selected_text(self.s.doc.layers[cur].name.clone())
                        .width(140.0)
                        .show_ui(ui, |ui| {
                            for (i, l) in self.s.doc.layers.iter().enumerate() {
                                ui.selectable_value(&mut chosen, i, &l.name);
                            }
                        });
                    if chosen != cur {
                        self.s.edit_doc(None, |d| d.current_layer = chosen);
                    }
                    ui.end_row();
                    ui.label("선 종류 축척");
                    let mut lts = self.s.doc.ltscale;
                    let r = ui.add(egui::DragValue::new(&mut lts).speed(0.05).range(1e-6..=1e9).max_decimals(4));
                    if r.on_hover_text("도면 전체의 점선 간격 배율 (LTSCALE)").changed() && lts > 0.0 {
                        self.s.edit_doc(Some(0x17_5CA1E), |d| d.ltscale = lts);
                    }
                    ui.end_row();
                    ui.label("테두리");
                    ui.horizontal(|ui| {
                        let (mut wf, mut imf) = (self.s.doc.wipeout_frame, self.s.doc.image_frame);
                        if ui.checkbox(&mut wf, "가림 영역").on_hover_text("가림 영역의 윤곽선 표시 (WIPEOUT 프레임)").changed() {
                            self.s.edit_doc(None, |d| d.wipeout_frame = wf);
                        }
                        if ui.checkbox(&mut imf, "이미지").on_hover_text("이미지의 윤곽선 표시 (IMAGEFRAME)").changed() {
                            self.s.edit_doc(None, |d| d.image_frame = imf);
                        }
                    });
                    ui.end_row();
                    ui.label("객체 수");
                    ui.label(self.s.doc.entities.len().to_string());
                    ui.end_row();
                    ui.label("레이어 수");
                    ui.label(self.s.doc.layers.len().to_string());
                    ui.end_row();
                    if let Some((lo, hi)) = self.s.doc.bounds() {
                        let d = hi - lo;
                        ui.label("크기");
                        ui.label(format!("{} × {} × {}", fmt(d.x), fmt(d.y), fmt(d.z)));
                        ui.end_row();
                    }
                });
                return;
            }

            let sel: Vec<usize> = self.s.sel.iter().copied().collect();
            let mut kinds: Vec<(&str, usize)> = Vec::new();
            for &i in &sel {
                let k = self.s.doc.entities[i].geom.kind_name();
                match kinds.iter_mut().find(|x| x.0 == k) {
                    Some(x) => x.1 += 1,
                    None => kinds.push((k, 1)),
                }
            }
            let summary: Vec<String> = kinds.iter().map(|(k, n)| format!("{k} {n}")).collect();
            ui.label(egui::RichText::new(summary.join(" · ")).color(theme::ACCENT));
            ui.add_space(6.0);
            section(ui, "일반");
            egui::Grid::new("common_props").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                // Layer.
                ui.label("레이어");
                let first = self.s.doc.entities[sel[0]].layer;
                let same = sel.iter().all(|i| self.s.doc.entities[*i].layer == first);
                let mut chosen: Option<usize> = None;
                egui::ComboBox::from_id_salt("sel_layer")
                    .selected_text(if same { self.s.doc.layers[first].name.clone() } else { "*여러 개*".into() })
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        for (i, l) in self.s.doc.layers.iter().enumerate() {
                            if ui.selectable_label(same && i == first, &l.name).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                if let Some(l) = chosen {
                    self.s.edit_doc(None, |d| sel.iter().for_each(|i| d.entities[*i].layer = l));
                }
                ui.end_row();
                // Colour.
                ui.label("색상");
                let c0 = self.s.doc.entities[sel[0]].color;
                let same_c = sel.iter().all(|i| self.s.doc.entities[*i].color == c0);
                let text = if !same_c {
                    "*여러 개*".to_string()
                } else {
                    match c0 {
                        EntColor::ByLayer => "도면층별 (ByLayer)".into(),
                        EntColor::ByBlock => "블록별 (ByBlock)".into(),
                        EntColor::Color(Color::Aci(i)) => STD_COLORS.iter().find(|x| x.0 == i).map(|x| x.1.to_string()).unwrap_or(format!("색상 {i}")),
                        EntColor::Color(Color::Rgb(r)) => format!("RGB {},{},{}", r.0, r.1, r.2),
                    }
                };
                let mut chosen_c: Option<EntColor> = None;
                egui::ComboBox::from_id_salt("sel_color").selected_text(text).width(140.0).show_ui(ui, |ui| {
                    if ui.selectable_label(same_c && c0 == EntColor::ByLayer, "도면층별 (ByLayer)").clicked() {
                        chosen_c = Some(EntColor::ByLayer);
                    }
                    for (i, name) in STD_COLORS {
                        let c = EntColor::Color(Color::Aci(*i));
                        let r = ui.horizontal(|ui| {
                            swatch(ui, Color::Aci(*i));
                            ui.selectable_label(same_c && c0 == c, *name)
                        });
                        if r.inner.clicked() {
                            chosen_c = Some(c);
                        }
                    }
                });
                if let Some(c) = chosen_c {
                    self.s.edit_doc(None, |d| sel.iter().for_each(|i| d.entities[*i].color = c));
                }
                ui.end_row();
                // Linetype.
                ui.label("선 종류");
                let l0 = self.s.doc.entities[sel[0]].linetype.clone();
                let same_l = sel.iter().all(|i| self.s.doc.entities[*i].linetype.eq_ignore_ascii_case(&l0));
                let mut chosen_l: Option<String> = None;
                egui::ComboBox::from_id_salt("sel_ltype")
                    .selected_text(if same_l { linetype_label(&l0) } else { "*여러 개*".into() })
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        chosen_l = linetype_list(ui, &self.s.doc, if same_l { Some(&l0) } else { None }, true);
                    });
                if let Some(lt) = chosen_l {
                    self.s.edit_doc(None, |d| {
                        d.ensure_linetype(&lt);
                        sel.iter().for_each(|i| d.entities[*i].linetype = lt.clone());
                    });
                }
                ui.end_row();
                ui.label("선 종류 축척");
                let mut s0 = self.s.doc.entities[sel[0]].ltscale;
                let r = ui.add(egui::DragValue::new(&mut s0).speed(0.05).range(1e-6..=1e9).max_decimals(4));
                if r.on_hover_text("이 객체의 점선 간격 배율 (도면 전체 배율에 곱해짐)").changed() && s0 > 0.0 {
                    self.s.edit_doc(Some(0x17_5CA1F), |d| sel.iter().for_each(|i| d.entities[*i].ltscale = s0));
                }
                ui.end_row();
            });
            if sel.len() == 1 {
                ui.add_space(8.0);
                section(ui, "형상");
                self.geometry_props(ui, sel[0]);
            }
        });
    }

    fn geometry_props(&mut self, ui: &mut egui::Ui, i: usize) {
        let mut g = self.s.doc.entities[i].geom.clone();
        let speed = (self.camera.view_height / 400.0).max(1e-6);
        let mut changed: Option<u64> = None;
        let mut field = 0u64;
        let mut num = |ui: &mut egui::Ui, label: &str, v: &mut f64, changed: &mut Option<u64>| {
            field += 1;
            ui.label(label);
            let r = ui.add(egui::DragValue::new(v).speed(speed).max_decimals(4).min_decimals(0));
            if r.changed() {
                *changed = Some(field);
            }
            ui.end_row();
        };
        let ro = |ui: &mut egui::Ui, label: &str, v: String| {
            ui.label(label);
            ui.label(egui::RichText::new(v).color(theme::TEXT_DIM));
            ui.end_row();
        };
        egui::Grid::new(("geom_props", i)).num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| match &mut g {
            Geom::Insert(ins) => {
                let before = ins.matrix();
                // A frozen copy of a dynamic block goes by the dynamic block's name.
                match &ins.block.source {
                    Some(src) => ro(ui, "블록 이름", format!("{} (동적)", src.name)),
                    None if ins.block.vis.is_some() => ro(ui, "블록 이름", format!("{} (동적)", ins.block.name)),
                    None => ro(ui, "블록 이름", ins.block.name.clone()),
                }
                // Dynamic blocks: pick the visibility state.
                let dynamic = if ins.block.vis.is_some() { Some((ins.block.clone(), Some(ins.state))) } else { ins.block.source.clone().map(|s| { let cur = crate::block::guess_state(&s, &ins.block); (s, cur) }) };
                if let Some((src, cur)) = dynamic
                    && let Some(v) = src.vis.clone()
                {
                    ui.label(if v.name.is_empty() { "가시성 상태".to_string() } else { v.name.clone() }).on_hover_text("동적 블록의 가시성 상태");
                    let mut pick = cur;
                    egui::ComboBox::from_id_salt(("vis_state", i)).width(150.0).selected_text(cur.and_then(|k| v.states.get(k)).map_or("(바뀐 상태)", |s| s.as_str())).show_ui(ui, |ui| {
                        for (k, name) in v.states.iter().enumerate() {
                            ui.selectable_value(&mut pick, Some(k), name);
                        }
                    });
                    ui.end_row();
                    if let Some(k) = pick
                        && pick != cur
                    {
                        if !std::sync::Arc::ptr_eq(&ins.block, &src) {
                            crate::block::switch_block(ins, src.clone());
                        }
                        ins.state = k;
                        changed = Some(9_004);
                    }
                }
                num(ui, "삽입점 X", &mut ins.pos.x, &mut changed);
                num(ui, "삽입점 Y", &mut ins.pos.y, &mut changed);
                num(ui, "삽입점 Z", &mut ins.pos.z, &mut changed);
                let old_scale = ins.scale;
                num(ui, "축척 X", &mut ins.scale.x, &mut changed);
                num(ui, "축척 Y", &mut ins.scale.y, &mut changed);
                num(ui, "축척 Z", &mut ins.scale.z, &mut changed);
                for k in 0..3 {
                    if ins.scale[k].abs() < 1e-12 {
                        ins.scale[k] = old_scale[k];
                    }
                }
                let mut r = ins.rotation.to_degrees();
                num(ui, "회전", &mut r, &mut changed);
                ins.rotation = r.to_radians();
                // Attributes ride along with the insert.
                let m = ins.matrix() * before.inverse();
                if !m.abs_diff_eq(glam::DMat4::IDENTITY, 1e-15) {
                    for a in &mut ins.attribs {
                        if let Geom::Text(t) = geom::transform(&Geom::Text(Box::new(a.text.clone())), &m) {
                            a.text = *t;
                        }
                    }
                }
                ro(ui, "블록 안 객체", ins.shown().count().to_string());
                for (k, a) in ins.attribs.iter_mut().enumerate() {
                    ui.label(&a.tag);
                    if ui.add(egui::TextEdit::singleline(&mut a.text.text).desired_width(160.0).id_salt(("attrib", i, k))).changed() {
                        changed = Some(93);
                    }
                    ui.end_row();
                }
            }
            Geom::Point(p) => {
                num(ui, "X", &mut p.x, &mut changed);
                num(ui, "Y", &mut p.y, &mut changed);
                num(ui, "Z", &mut p.z, &mut changed);
            }
            Geom::Image(img) => {
                match (&img.ole, &img.underlay) {
                    (_, Some(u)) => {
                        ro(ui, "종류", format!("{} 언더레이", u.kind.label()));
                        ro(ui, "파일", u.path.clone());
                        ro(ui, "페이지", u.page.clone());
                    }
                    (Some(o), _) => {
                        ro(ui, "종류", format!("OLE 개체 ({})", o.class));
                        if o.picture.is_some() {
                            ro(ui, "픽셀", format!("{} × {}", img.size[0], img.size[1]));
                        } else {
                            ro(ui, "그림", "표시할 수 없는 형식".to_string());
                        }
                    }
                    (None, None) => {
                        ro(ui, "파일", img.path.clone());
                        ro(ui, "픽셀", format!("{} × {}", img.size[0], img.size[1]));
                    }
                }
                num(ui, "위치 X", &mut img.pos.x, &mut changed);
                num(ui, "위치 Y", &mut img.pos.y, &mut changed);
                num(ui, "위치 Z", &mut img.pos.z, &mut changed);
                // Width in drawing units; the height follows.
                let mut width = img.u.length() * img.size[0];
                let before = width;
                ui.label("폭");
                if ui.add(egui::DragValue::new(&mut width).speed(0.5).max_decimals(4).range(1e-6..=f64::MAX)).changed() && width != before && before > 0.0 {
                    let k = width / before;
                    img.u *= k;
                    img.v *= k;
                    changed = Some(9_002);
                }
                ui.end_row();
                ro(ui, "높이", fmt(img.v.length() * img.size[1]));
            }
            Geom::Wipeout(pts) => {
                ro(ui, "꼭짓점", pts.len().to_string());
            }
            Geom::Tolerance(t) => {
                use crate::tolerance::{SYMBOLS, first_row, set_first_row};
                let (mut sym, mut tol, datums) = first_row(&t.text);
                let mut datums = datums.join(" ");
                let before = (sym, tol.clone(), datums.clone());
                ui.label("기호");
                let name = |c: Option<char>| c.and_then(|c| SYMBOLS.iter().find(|s| s.0 == c)).map_or("없음", |s| s.1);
                egui::ComboBox::from_id_salt(("tol_sym", i)).selected_text(name(sym)).show_ui(ui, |ui| {
                    ui.selectable_value(&mut sym, None, "없음");
                    for (c, n, _) in SYMBOLS {
                        ui.selectable_value(&mut sym, Some(*c), *n);
                    }
                });
                ui.end_row();
                ui.label("공차");
                ui.add(egui::TextEdit::singleline(&mut tol).desired_width(150.0)).on_hover_text("Ø = 지름, (M) (L) (S) (P) = 재료 조건 등");
                ui.end_row();
                ui.label("데이텀");
                ui.add(egui::TextEdit::singleline(&mut datums).desired_width(150.0)).on_hover_text("띄어쓰기로 구분, 최대 3개 (예: A B(M) C)");
                ui.end_row();
                if (sym, tol.clone(), datums.clone()) != before {
                    let ds: Vec<String> = datums.split_whitespace().map(str::to_string).collect();
                    t.text = set_first_row(&t.text, sym, &tol, &ds);
                    changed = Some(9_003);
                }
                num(ui, "높이", &mut t.height, &mut changed);
                num(ui, "위치 X", &mut t.pos.x, &mut changed);
                num(ui, "위치 Y", &mut t.pos.y, &mut changed);
                num(ui, "위치 Z", &mut t.pos.z, &mut changed);
            }
            Geom::XLine { base, dir, .. } => {
                num(ui, "기준점 X", &mut base.x, &mut changed);
                num(ui, "기준점 Y", &mut base.y, &mut changed);
                num(ui, "기준점 Z", &mut base.z, &mut changed);
                let mut deg = dir.y.atan2(dir.x).to_degrees();
                let before = deg;
                ui.label("각도 (°)");
                if ui.add(egui::DragValue::new(&mut deg).speed(0.5).max_decimals(3)).changed() && deg != before {
                    let a = deg.to_radians();
                    *dir = DVec3::new(a.cos(), a.sin(), 0.0);
                    changed = Some(9_001);
                }
                ui.end_row();
            }
            Geom::Line(a, b) => {
                num(ui, "시작 X", &mut a.x, &mut changed);
                num(ui, "시작 Y", &mut a.y, &mut changed);
                num(ui, "시작 Z", &mut a.z, &mut changed);
                num(ui, "끝 X", &mut b.x, &mut changed);
                num(ui, "끝 Y", &mut b.y, &mut changed);
                num(ui, "끝 Z", &mut b.z, &mut changed);
                let d = *b - *a;
                let mut len = d.length();
                let before = len;
                num(ui, "길이", &mut len, &mut changed);
                if (len - before).abs() > 0.0 && before > 0.0 {
                    *b = *a + d * (len / before);
                }
                ro(ui, "각도", format!("{}°", fmt(d.y.atan2(d.x).to_degrees())));
            }
            Geom::Circle { center, radius, .. } => {
                num(ui, "중심 X", &mut center.x, &mut changed);
                num(ui, "중심 Y", &mut center.y, &mut changed);
                num(ui, "중심 Z", &mut center.z, &mut changed);
                num(ui, "반지름", radius, &mut changed);
                *radius = radius.max(1e-9);
                let mut dia = *radius * 2.0;
                num(ui, "지름", &mut dia, &mut changed);
                *radius = (dia / 2.0).max(1e-9);
                ro(ui, "둘레", fmt(std::f64::consts::TAU * *radius));
                ro(ui, "면적", fmt(std::f64::consts::PI * *radius * *radius));
            }
            Geom::Arc { center, radius, start, end, .. } => {
                num(ui, "중심 X", &mut center.x, &mut changed);
                num(ui, "중심 Y", &mut center.y, &mut changed);
                num(ui, "중심 Z", &mut center.z, &mut changed);
                num(ui, "반지름", radius, &mut changed);
                *radius = radius.max(1e-9);
                let mut s = start.to_degrees();
                let mut e = end.to_degrees();
                num(ui, "시작 각도", &mut s, &mut changed);
                num(ui, "끝 각도", &mut e, &mut changed);
                *start = s.to_radians();
                *end = e.to_radians();
                ro(ui, "호 길이", fmt(*radius * geom::ccw_sweep(*start, *end)));
            }
            Geom::Polyline { verts, normal, closed } => {
                ro(ui, "정점 수", verts.len().to_string());
                ui.label("닫힘");
                if ui.checkbox(closed, "").changed() {
                    changed = Some(99);
                }
                ui.end_row();
                let pts = geom::polyline_points(verts, *normal, *closed);
                let len: f64 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
                ro(ui, "길이", fmt(len));
                if *closed {
                    let (ax, ay) = geom::plane_axes(*normal);
                    let flat: Vec<DVec2> = pts.iter().map(|p| DVec2::new(p.dot(ax), p.dot(ay))).collect();
                    let area: f64 = flat.windows(2).map(|w| w[0].perp_dot(w[1])).sum::<f64>() * 0.5;
                    ro(ui, "면적", fmt(area.abs()));
                }
            }
            Geom::Mesh(f) => {
                ro(ui, "면 수", f.len().to_string());
            }
            Geom::Viewport(v) => {
                let scale = v.height / v.view_height.max(1e-12);
                ro(ui, "축척", if scale >= 1.0 { format!("{}:1", fmt(scale)) } else { format!("1:{}", fmt(1.0 / scale)) });
                ro(ui, "크기", format!("{} × {}", fmt(v.width), fmt(v.height)));
                num(ui, "중심 X", &mut v.center.x, &mut changed);
                num(ui, "중심 Y", &mut v.center.y, &mut changed);
                if !v.frozen.is_empty() {
                    ro(ui, "숨긴 레이어", v.frozen.join(", "));
                }
            }
            Geom::Solid(s) => {
                if s.kind == crate::doc::SolidKind::Region {
                    ro(ui, "면적", fmt(s.area()));
                } else {
                    ro(ui, "부피", fmt(s.volume().abs()));
                    ro(ui, "겉넓이", fmt(s.area()));
                }
                let (lo, hi) = s.mesh.pos.iter().fold((DVec3::splat(f64::MAX), DVec3::splat(f64::MIN)), |(a, b), p| (a.min(*p), b.max(*p)));
                if lo.x <= hi.x {
                    ro(ui, "크기", format!("{} × {} × {}", fmt(hi.x - lo.x), fmt(hi.y - lo.y), fmt(hi.z - lo.z)));
                }
                ro(ui, "모서리 수", s.mesh.edges.len().to_string());
            }
            Geom::Ellipse(e) => {
                num(ui, "중심 X", &mut e.center.x, &mut changed);
                num(ui, "중심 Y", &mut e.center.y, &mut changed);
                num(ui, "중심 Z", &mut e.center.z, &mut changed);
                let mut ra = e.major.length();
                let before = ra;
                num(ui, "장축 반지름", &mut ra, &mut changed);
                if before > 0.0 && ra > 0.0 && ra != before {
                    e.major *= ra / before;
                    e.ratio = (e.ratio * before / ra).min(1.0e6);
                }
                let mut rb = e.major.length() * e.ratio;
                let before_b = rb;
                num(ui, "단축 반지름", &mut rb, &mut changed);
                if rb > 0.0 && rb != before_b {
                    e.ratio = rb / e.major.length().max(1e-300);
                }
                if e.is_closed() {
                    let (a, b) = (e.major.length(), e.major.length() * e.ratio);
                    // Ramanujan's perimeter approximation.
                    let h = ((a - b) / (a + b)).powi(2);
                    ro(ui, "둘레", fmt(std::f64::consts::PI * (a + b) * (1.0 + 3.0 * h / (10.0 + (4.0 - 3.0 * h).sqrt()))));
                    ro(ui, "면적", fmt(std::f64::consts::PI * a * b));
                }
            }
            Geom::Spline(sp) => {
                ro(ui, "차수", sp.degree.to_string());
                ro(ui, "조정점 수", sp.ctrl.len().to_string());
                if !sp.fit.is_empty() {
                    ro(ui, "맞춤점 수", sp.fit.len().to_string());
                }
                ro(ui, "닫힘", if sp.closed { "예" } else { "아니오" }.into());
            }
            Geom::Hatch(h) => {
                ui.label("패턴");
                let mut pick: Option<&'static str> = None;
                egui::ComboBox::from_id_salt(("hatch_pat", i)).selected_text(&h.pattern).width(150.0).show_ui(ui, |ui| {
                    for (name, desc) in crate::hatch::pattern_names() {
                        if ui.selectable_label(h.pattern == name, format!("{name}  {desc}")).clicked() {
                            pick = Some(name);
                        }
                    }
                });
                if let Some(name) = pick {
                    let nh = crate::hatch::new_hatch(h.loops.clone(), h.normal, name, h.scale, h.angle);
                    **h = crate::doc::Hatch { origin: h.origin, ..nh };
                    changed = Some(95);
                }
                ui.end_row();
                if !h.solid {
                    num(ui, "축척", &mut h.scale, &mut changed);
                    h.scale = h.scale.max(1e-6);
                    let mut a = h.angle.to_degrees();
                    num(ui, "각도", &mut a, &mut changed);
                    h.angle = a.to_radians();
                }
                ro(ui, "경계 수", h.loops.len().to_string());
                ro(ui, "면적", fmt(crate::hatch::hatch_area(h)));
            }
            Geom::Dim(d) => {
                ro(ui, "측정값", crate::dim::format_value(crate::dim::measurement(d)));
                ui.label("문자 대체");
                if ui.add(egui::TextEdit::singleline(&mut d.text).hint_text("비우면 측정값, <> = 측정값").desired_width(160.0)).changed() {
                    changed = Some(94);
                }
                ui.end_row();
                num(ui, "문자 높이", &mut d.height, &mut changed);
                d.height = d.height.max(1e-9);
            }
            Geom::AttDef(a) => {
                for (label, v, key) in [("태그", &mut a.tag, 80u64), ("프롬프트", &mut a.prompt, 81), ("기본값", &mut a.text.text, 82)] {
                    ui.label(label);
                    if ui.add(egui::TextEdit::singleline(v).desired_width(170.0)).changed() {
                        changed = Some(key);
                    }
                    ui.end_row();
                }
                ui.label("");
                ui.horizontal(|ui| {
                    for (bit, label, tip) in [
                        (crate::doc::ATT_INVISIBLE, "숨김", "삽입한 블록에서 값을 표시하지 않음"),
                        (crate::doc::ATT_CONSTANT, "고정", "값을 묻지 않고 기본값을 그대로 표시"),
                    ] {
                        let mut on = a.flags & bit != 0;
                        if ui.checkbox(&mut on, label).on_hover_text(tip).changed() {
                            a.flags ^= bit;
                            changed = Some(83);
                        }
                    }
                });
                ui.end_row();
                let t = &mut a.text;
                num(ui, "높이", &mut t.height, &mut changed);
                t.height = t.height.max(1e-9);
                let mut rot = t.rotation.to_degrees();
                num(ui, "회전", &mut rot, &mut changed);
                t.rotation = rot.to_radians();
                num(ui, "삽입 X", &mut t.pos.x, &mut changed);
                num(ui, "삽입 Y", &mut t.pos.y, &mut changed);
                num(ui, "삽입 Z", &mut t.pos.z, &mut changed);
            }
            Geom::Text(t) => {
                ui.label("내용");
                let r = ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(if t.mtext { 3 } else { 1 }).desired_width(170.0));
                if r.changed() {
                    changed = Some(98);
                }
                ui.end_row();
                ui.label("스타일");
                let mut chosen: Option<crate::doc::TextStyle> = None;
                egui::ComboBox::from_id_salt(("text_style", i)).selected_text(&t.style).width(150.0).show_ui(ui, |ui| {
                    for st in &self.s.doc.styles {
                        let label = if st.bigfont.is_empty() { format!("{}  ({})", st.name, st.font) } else { format!("{}  ({}, {})", st.name, st.font, st.bigfont) };
                        if ui.selectable_label(st.name == t.style, label).clicked() {
                            chosen = Some(st.clone());
                        }
                    }
                });
                if let Some(st) = chosen {
                    t.style = st.name;
                    t.font = st.font;
                    t.bigfont = st.bigfont;
                    changed = Some(97);
                }
                ui.end_row();
                num(ui, "높이", &mut t.height, &mut changed);
                t.height = t.height.max(1e-9);
                let mut rot = t.rotation.to_degrees();
                num(ui, "회전", &mut rot, &mut changed);
                t.rotation = rot.to_radians();
                num(ui, "폭 비율", &mut t.width, &mut changed);
                t.width = t.width.max(0.01);
                num(ui, "삽입 X", &mut t.pos.x, &mut changed);
                num(ui, "삽입 Y", &mut t.pos.y, &mut changed);
                num(ui, "삽입 Z", &mut t.pos.z, &mut changed);
                ui.label("정렬");
                let names = ["왼쪽", "가운데", "오른쪽"];
                egui::ComboBox::from_id_salt(("text_align", i)).selected_text(names[t.halign.min(2) as usize]).width(90.0).show_ui(ui, |ui| {
                    for (k, n) in names.iter().enumerate() {
                        if ui.selectable_label(t.halign as usize == k, *n).clicked() {
                            t.halign = k as u8;
                            changed = Some(96);
                        }
                    }
                });
                ui.end_row();
                let found = |f: &str| f.is_empty() || crate::text::font_available(f);
                if !found(&t.font) || !found(&t.bigfont) {
                    ui.label("");
                    ui.label(egui::RichText::new("글꼴 파일이 없어 맑은 고딕으로 표시").color(theme::TEXT_DIM).size(11.5))
                        .on_hover_text(format!("{} {}\n도면 폴더나 %APPDATA%\\ttukttak-cad\\fonts 에 넣으면 사용합니다.", t.font, t.bigfont));
                    ui.end_row();
                }
            }
        });
        if let Some(f) = changed {
            self.s.apply_coalesced(vec![Op::Set(i, g)], (i as u64) << 8 | f);
        }
    }

    // --- bottom: command line and status bar -----------------------------------

    fn command_line(&mut self, ui: &mut egui::Ui, now: f64) {
        // Every line has the same fixed height, so the history shows whole
        // lines only and the input row lines up with them.
        const ROW: f32 = 19.0;
        const LINES: usize = 4;
        let font = FontId::proportional(13.0);
        ui.add_space(3.0);
        let h = ROW * LINES as f32;
        egui::ScrollArea::vertical().max_height(h).min_scrolled_height(h).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let start = self.s.log.len().saturating_sub(80);
            for (k, line) in &self.s.log[start..] {
                let c = match k {
                    LogKind::Input => theme::TEXT,
                    LogKind::Info => theme::TEXT_DIM,
                    LogKind::Error => theme::ERROR,
                };
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
                ui.painter().with_clip_rect(r).text(r.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, line, font.clone(), c);
            }
        });
        ui.add_space(2.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW + 4.0), Sense::hover());
        {
            let prompt = self.s.prompt();
            let active = self.s.cmd.is_some() || self.s.selecting;
            // Marker, prompt and input are laid out by hand on one centre
            // line, so they share a baseline whatever the fonts' metrics.
            let painter = ui.painter_at(row);
            let y = row.center().y;
            painter.text(pos2(row.left() + 3.0, y), Align2::LEFT_CENTER, "›", font.clone(), theme::ACCENT);
            let g = painter.layout_no_wrap(format!("{prompt} "), font.clone(), if active { theme::ACCENT } else { theme::TEXT });
            let text_h = g.size().y;
            let x = row.left() + 14.0;
            painter.galley(pos2(x, y - text_h / 2.0), g.clone(), theme::TEXT);
            let input = Rect::from_min_max(pos2(x + g.size().x, y - text_h / 2.0), pos2(row.right(), y + text_h / 2.0));
            let id = egui::Id::unique("cmdline");
            let resp = ui.put(
                input,
                egui::TextEdit::singleline(&mut self.cmd_text)
                    .id(id)
                    .font(font.clone())
                    .margin(egui::Margin::ZERO)
                    .desired_width(f32::INFINITY)
                    .hint_text(if self.s.cmd.is_none() { "명령 입력 (예: L, 원, @100,0)" } else { "값 입력 또는 Enter" })
                    .frame(egui::Frame::NONE),
            );
            // Typing anywhere goes to the command line, as in AutoCAD.
            if ui.ctx().memory(|m| m.focused().is_none()) && self.pending.is_none() && self.open_error.is_none() && self.renaming.is_none() && self.text_edit.is_none() {
                resp.request_focus();
            }
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let space = self.cmd_text.ends_with(' ') && !self.s.wants_text();
            if enter || space {
                let text = std::mem::take(&mut self.cmd_text);
                self.submit(&text, now);
                resp.request_focus();
            }
        }
        ui.add_space(3.0);
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let c = self.cursor.unwrap_or(DVec3::ZERO);
            ui.label(egui::RichText::new(format!("{:>12}  {:>12}  {:>10}", fmt4(c.x), fmt4(c.y), fmt4(c.z))).monospace().color(theme::TEXT_DIM));
            ui.separator();
            chip(ui, &mut self.grid, "그리드", "F7");
            chip(ui, &mut self.ortho, "직교", "F8");
            chip(ui, &mut self.osnap, "객체 스냅", "F3");
            ui.separator();
            let l = &self.s.doc.layers[self.s.doc.current_layer];
            swatch(ui, l.color);
            ui.label(egui::RichText::new(&l.name).color(theme::TEXT));
            // Model space and the drawing's sheets.
            ui.separator();
            let mut to = None;
            let (mut rename, mut delete) = (None, None);
            let space = self.s.doc.space;
            if ui.selectable_label(space.is_none(), "모형").on_hover_text("모형 공간").clicked() {
                to = Some(None);
            }
            for (k, l) in self.s.doc.layouts.iter().enumerate() {
                if let Some((j, text)) = &mut self.renaming_layout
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
                    self.renaming_layout = Some((k, l.name.clone()));
                }
                r.context_menu(|ui| {
                    if ui.button("이름 바꾸기").clicked() {
                        self.renaming_layout = Some((k, l.name.clone()));
                        ui.close();
                    }
                    if ui.button("배치 지우기").clicked() {
                        delete = Some(k);
                        ui.close();
                    }
                });
            }
            if ui.small_button("+").on_hover_text("새 배치").clicked() {
                let k = self.s.add_layout();
                to = Some(Some(k));
            }
            if space.is_some() && ui.small_button("뷰포트").on_hover_text("뷰포트 만들기 (MVIEW): 두 구석점을 지정하면 모형 전체가 들어갑니다").clicked() {
                self.s.start("MVIEW");
            }
            if let Some((k, name)) = rename {
                self.renaming_layout = None;
                self.s.rename_layout(k, &name);
            }
            if let Some(k) = delete {
                self.s.delete_layout(k);
                // The views kept by sheet index shift with it.
                self.follow_space();
                self.space_cams.retain(|s, _| s.is_none());
            }
            if let Some(to) = to {
                self.switch_space(to);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let proj = if self.camera.projection == Projection::Perspective { "원근" } else { "평행" };
                ui.label(egui::RichText::new(format!("{proj} · 객체 {}", self.s.doc.entities.len())).color(theme::TEXT_DIM));
            });
        });
    }

    /// Shows model space or a sheet, each with the view it had.
    fn switch_space(&mut self, to: Option<usize>) {
        if to == self.s.doc.space {
            return;
        }
        if self.s.block_edit.is_some() {
            self.s.error("블록 편집 중에는 배치를 바꿀 수 없습니다");
            return;
        }
        self.s.set_space(to);
        self.follow_space();
    }

    /// The view of the space shown, when that changed (tabs, undo, a
    /// deleted sheet).
    fn follow_space(&mut self) {
        let to = self.s.doc.space;
        if to == self.cam_space {
            return;
        }
        self.space_cams.insert(self.cam_space, self.camera.clone());
        self.cam_space = to;
        self.anim = None;
        match self.space_cams.get(&to) {
            Some(c) => self.camera = c.clone(),
            None => {
                // A sheet is flat: seen from above.
                self.camera.set_view(crate::camera::StdView::Top);
                self.camera.projection = Projection::Ortho;
                self.fit_pending = true;
            }
        }
    }

    // --- viewport ----------------------------------------------------------------

    fn viewport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, now: f64) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let size_px = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];
        let aspect = rect.width().max(1.0) as f64 / rect.height().max(1.0) as f64;
        self.view_aspect = aspect;

        if self.fit_pending {
            self.camera = self.fitted(self.camera.clone());
            self.fit_pending = false;
        }
        if let Some((from, to, t0)) = &self.anim {
            let t = ((now - t0) / 0.28).min(1.0);
            self.camera = Camera::lerp(from, to, t);
            if t >= 1.0 {
                self.anim = None;
            } else {
                ctx.request_repaint();
            }
        }

        let Some(rs) = frame.wgpu_render_state() else {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "wgpu를 사용할 수 없습니다", FontId::default(), Color32::RED);
            return;
        };
        let vp = self.viewport.get_or_insert_with(|| Viewport::new(&rs.device));
        let key = (self.s.version, self.s.sel_version, ppp);
        if self.uploaded != key {
            vp.upload(&rs.device, &rs.queue, &self.s.doc, &self.s.cache, self.s.model_cache.as_ref(), &self.s.sel, ppp);
            self.uploaded = key;
        }

        // --- navigation
        let shift = ui.input(|i| i.modifiers.shift);
        let navigating = resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary);
        if resp.dragged_by(egui::PointerButton::Middle) && !shift {
            let d = resp.drag_delta();
            self.anim = None;
            self.camera.pan(DVec2::new(d.x as f64, d.y as f64), rect.height() as f64);
        }
        if resp.dragged_by(egui::PointerButton::Secondary) || (resp.dragged_by(egui::PointerButton::Middle) && shift) {
            let d = resp.drag_delta();
            self.anim = None;
            self.camera.orbit(DVec2::new(d.x as f64, d.y as f64));
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0
                && let Some(p) = resp.hover_pos()
            {
                self.anim = None;
                let ndc = DVec2::new(((p.x - rect.left()) / rect.width() * 2.0 - 1.0) as f64, (1.0 - (p.y - rect.top()) / rect.height() * 2.0) as f64);
                self.camera.zoom_at((-scroll as f64 * 0.0025).exp(), ndc, aspect);
            }
        }
        if resp.double_clicked_by(egui::PointerButton::Middle) {
            self.zoom_extents(now);
        }
        // Double-click text to edit it, a block to open it in the block editor.
        if resp.double_clicked()
            && self.s.cmd.is_none()
            && let Some(i) = self.hover
        {
            match &self.s.doc.entities[i].geom {
                Geom::Text(t) => self.text_edit = Some((i, t.text.clone())),
                Geom::Insert(ins) if !ins.block.name.starts_with('*') => {
                    let name = ins.block.name.clone();
                    self.s.begin_block_edit(&name);
                }
                _ => {}
            }
        }

        let normal = self.work_normal();
        let vp = self.viewport.as_mut().unwrap();
        let proj = Projector::new(vp.view_proj(&self.camera, aspect), DVec2::new(rect.min.x as f64, rect.min.y as f64), DVec2::new(rect.width() as f64, rect.height() as f64));
        self.s.normal = normal;

        // --- cursor, snap, ortho
        let demo = self.demo_cursor.map(|(fx, fy)| rect.min + vec2(rect.width() * fx, rect.height() * fy));
        let hover_pos = demo.or(resp.hover_pos()).filter(|_| !navigating);
        self.snap = None;
        self.hover = None;
        self.hot_grip = None;
        let mut cursor = None;
        if let Some(hp) = hover_pos {
            let sp = DVec2::new(hp.x as f64, hp.y as f64);
            let mut p = proj.on_plane(sp, DVec3::ZERO, normal);
            let base = self.s.base();
            if self.s.wants_point() && self.osnap {
                self.snap = pick::snap(&self.s.doc, &self.s.cache, &proj, sp, APERTURE, base);
                if let Some(sn) = self.snap {
                    p = Some(sn.p);
                }
            }
            if self.ortho
                && self.snap.is_none()
                && let (Some(b), Some(q)) = (base, p)
            {
                let (ax, ay) = geom::plane_axes(normal);
                let d = q - b;
                p = Some(if d.dot(ax).abs() >= d.dot(ay).abs() { b + ax * d.dot(ax) } else { b + ay * d.dot(ay) });
            }
            cursor = p;
            if !self.s.wants_point() || self.s.cmd.is_none() {
                self.hover = pick::pick(&self.s.doc, &self.s.cache, &proj, sp, APERTURE * 0.7);
            }
            if self.s.cmd.is_none() && !self.s.sel.is_empty() && self.s.sel.len() <= 400 {
                'outer: for &i in &self.s.sel {
                    for (k, g) in geom::grips(&self.s.doc.entities[i].geom).iter().enumerate() {
                        if proj.to_screen(*g).is_some_and(|q| (q - sp).abs().max_element() <= GRIP_SIZE as f64 * 0.75) {
                            self.hot_grip = Some((i, k));
                            break 'outer;
                        }
                    }
                }
            }
        }
        self.cursor = cursor.or(self.cursor);
        self.s.cursor = cursor;
        self.s.hover = self.hover;

        // --- clicks and selection window
        let idle_or_selecting = self.s.cmd.is_none() || self.s.selecting;
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let (Some((e, k)), true) = (self.hot_grip, self.s.cmd.is_none()) {
                let from = geom::grips(&self.s.doc.entities[e].geom)[k];
                self.s.start_cmd(Box::new(GripCmd { entity: e, grip: k, from }));
                self.grip_dragging = true;
            } else if idle_or_selecting {
                self.window_start = ui.input(|i| i.pointer.press_origin());
            }
        }
        if resp.drag_stopped_by(egui::PointerButton::Primary) {
            if self.grip_dragging {
                self.grip_dragging = false;
                if let Some(p) = cursor {
                    self.s.point(p);
                }
            }
            if let (Some(a), Some(b)) = (self.window_start.take(), ui.input(|i| i.pointer.interact_pos())) {
                let crossing = b.x < a.x;
                let to = |p: Pos2| DVec2::new(p.x as f64, p.y as f64);
                let items = pick::in_rect(&self.s.doc, &self.s.cache, &proj, to(a), to(b), crossing);
                let remove = ui.input(|i| i.modifiers.shift);
                self.s.select(items, remove);
            }
        }
        if resp.clicked_by(egui::PointerButton::Primary) {
            if self.s.wants_point() {
                if let Some(p) = cursor {
                    self.s.point(p);
                }
            } else if self.s.wants_pick() {
                let sp = resp.interact_pointer_pos().map(|p| DVec2::new(p.x as f64, p.y as f64));
                let on = self.hover.zip(sp).and_then(|(i, sp)| pick::entity_distance(&self.s.doc, &self.s.cache, &proj, i, sp)).map(|(_, p)| p);
                let at = on.or(cursor).unwrap_or(DVec3::ZERO);
                self.s.feed(crate::tools::Input::Pick(self.hover, at));
            } else if let (Some((e, k)), true) = (self.hot_grip, self.s.cmd.is_none()) {
                let from = geom::grips(&self.s.doc.entities[e].geom)[k];
                self.s.start_cmd(Box::new(GripCmd { entity: e, grip: k, from }));
            } else if let Some(h) = self.hover {
                let remove = ui.input(|i| i.modifiers.shift);
                self.s.select([h], remove);
            } else if self.s.cmd.is_none() {
                self.s.clear_selection();
            }
        }
        if resp.clicked_by(egui::PointerButton::Secondary) {
            self.s.enter();
        }

        // --- GPU render
        let mut top: Vec<WorldLine> = Vec::new();
        let push_geom = |g: &Geom, color: [f32; 4], width: f32, top: &mut Vec<WorldLine>| {
            for s in geom::strips(g) {
                for w in s.windows(2) {
                    top.push(WorldLine { a: w[0], b: w[1], color, width });
                }
            }
            if let Geom::Point(p) = g {
                let m = proj.world_per_px(*p) * 5.0;
                for d in [DVec3::X, DVec3::Y] {
                    top.push(WorldLine { a: *p - d * m, b: *p + d * m, color, width });
                }
            }
        };
        // Trim shows only the piece that will go, in red.
        let trimming = self.s.active_name() == Some("자르기");
        let hatching = self.s.active_name() == Some("해치");
        if let Some(h) = self.hover
            && !self.s.sel.contains(&h)
            && !trimming
        {
            let c = self.s.doc.resolve_color(&self.s.doc.entities[h]).to_f32();
            let light = c.map(|v| v * 0.6 + 0.4);
            push_geom(&self.s.doc.entities[h].geom, [light[0], light[1], light[2], 0.95], 2.6, &mut top);
        }
        for i in self.s.working_set() {
            if let Some(e) = self.s.doc.entities.get(i) {
                push_geom(&e.geom, [render::ACCENT[0], render::ACCENT[1], render::ACCENT[2], 0.55], 2.4, &mut top);
            }
        }
        if let Some(c) = cursor {
            let (color, width) = if trimming {
                ([1.0, 0.32, 0.30, 0.95], 3.0)
            } else if hatching {
                ([render::ACCENT[0], render::ACCENT[1], render::ACCENT[2], 0.9], 1.6)
            } else {
                ([0.92, 0.94, 0.97, 0.9], 1.4)
            };
            for g in self.s.preview(c) {
                push_geom(&g, color, width, &mut top);
            }
        }
        let recreated = vp.render(&rs.device, &rs.queue, &self.camera, size_px, ppp, self.grid, &top);
        let view = vp.output_view().expect("rendered");
        {
            let mut renderer = rs.renderer.write();
            match self.texture {
                Some(id) if recreated => renderer.update_egui_texture_from_wgpu_texture(&rs.device, view, wgpu::FilterMode::Nearest, id),
                Some(_) => {}
                None => self.texture = Some(renderer.register_native_texture(&rs.device, view, wgpu::FilterMode::Nearest)),
            }
        }
        let painter = ui.painter_at(rect);
        painter.image(self.texture.unwrap(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        // --- 2D overlays
        let to_pos = |q: DVec2| pos2(q.x as f32, q.y as f32);
        if self.s.cmd.is_none() {
            for &i in self.s.sel.iter().take(400) {
                for (k, g) in geom::grips(&self.s.doc.entities[i].geom).iter().enumerate() {
                    if let Some(q) = proj.to_screen(*g) {
                        let hot = self.hot_grip == Some((i, k));
                        let r = Rect::from_center_size(to_pos(q), Vec2::splat(GRIP_SIZE));
                        painter.rect_filled(r, 1.0, if hot { Color32::from_rgb(255, 90, 70) } else { theme::ACCENT });
                        painter.rect_stroke(r, 1.0, Stroke::new(1.0, Color32::from_rgb(230, 240, 255)), StrokeKind::Middle);
                    }
                }
            }
        }
        if let (Some(a), Some(b)) = (self.window_start, hover_pos.or_else(|| ui.input(|i| i.pointer.interact_pos()))) {
            let r = Rect::from_two_pos(a, b);
            let crossing = b.x < a.x;
            let (fill, stroke) = if crossing {
                (Color32::from_rgba_unmultiplied(80, 200, 120, 28), Color32::from_rgb(90, 210, 130))
            } else {
                (Color32::from_rgba_unmultiplied(77, 158, 255, 30), theme::ACCENT)
            };
            painter.rect_filled(r, 0.0, fill);
            if crossing {
                let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
                painter.extend(Shape::dashed_line(&pts, Stroke::new(1.0, stroke), 5.0, 4.0));
            } else {
                painter.rect_stroke(r, 0.0, Stroke::new(1.0, stroke), StrokeKind::Middle);
            }
        }
        if let Some(sn) = self.snap
            && let Some(q) = proj.to_screen(sn.p)
        {
            draw_snap_marker(&painter, to_pos(q), sn.kind);
            let label_pos = to_pos(q) + vec2(12.0, 12.0);
            tooltip_box(&painter, label_pos, sn.kind.label(), theme::SNAP);
        }
        if let Some(hp) = hover_pos {
            // The system's own crosshair: always where the mouse is, even
            // when a frame is late. Ours adds the guide lines and pick box.
            ctx.set_cursor_icon(CursorIcon::Crosshair);
            draw_crosshair(&painter, rect, hp, self.s.wants_point());
            // Dynamic input: distance and angle from the base point.
            if let (Some(b), Some(c)) = (self.s.base(), cursor)
                && self.snap.is_none_or(|_| true)
            {
                let d = c - b;
                let (ax, ay) = geom::plane_axes(normal);
                let ang = d.dot(ay).atan2(d.dot(ax)).to_degrees().rem_euclid(360.0);
                let text = format!("{}  <  {}°", fmt(d.length()), fmt(ang));
                let off = if self.snap.is_some() { vec2(16.0, 32.0) } else { vec2(18.0, 18.0) };
                tooltip_box(&painter, hp + off, &text, theme::TEXT);
            }
        }
        draw_axis_triad(&painter, rect, &self.camera);
        if let Some(be) = &self.s.block_edit
            && let Some(q) = proj.to_screen(be.base)
        {
            // The block's base point: where inserts put it.
            let c = to_pos(q);
            let red = Color32::from_rgb(235, 80, 70);
            painter.line_segment([c - vec2(9.0, 0.0), c + vec2(9.0, 0.0)], Stroke::new(1.5, red));
            painter.line_segment([c - vec2(0.0, 9.0), c + vec2(0.0, 9.0)], Stroke::new(1.5, red));
            painter.circle_stroke(c, 5.0, Stroke::new(1.5, red));
            painter.text(c + vec2(8.0, -8.0), Align2::LEFT_BOTTOM, "기준점", FontId::proportional(11.0), red);
        }
        if self.s.block_edit.is_some() {
            self.block_edit_bar(ui, rect);
        }
        if self.s.doc.entities.is_empty() && self.s.cmd.is_none() && self.s.block_edit.is_none() {
            painter.text(
                rect.center() + vec2(0.0, -10.0),
                Align2::CENTER_CENTER,
                "빈 도면입니다",
                theme::title_font(20.0),
                theme::TEXT_DIM.gamma_multiply(0.8),
            );
            painter.text(
                rect.center() + vec2(0.0, 16.0),
                Align2::CENTER_CENTER,
                "위의 도구를 누르거나 명령을 입력해 그리기 시작하세요 · DXF 파일을 끌어다 놓으면 열립니다",
                FontId::proportional(13.0),
                theme::TEXT_DIM.gamma_multiply(0.7),
            );
        }
        self.view_buttons(ui, rect, now);
        if self.s.cmd.is_some() || hover_pos.is_some() {
            ctx.request_repaint();
        }
    }

    /// The bar shown while a block is open: its name, save and cancel.
    fn block_edit_bar(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let Some(be) = &self.s.block_edit else { return };
        let name = be.block.name.clone();
        let changed = self.s.block_edit_changed();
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
            self.s.end_block_edit(save);
        }
        if base {
            self.run("BASE");
        }
    }

    fn view_buttons(&mut self, ui: &mut egui::Ui, rect: Rect, now: f64) {
        let mut action: Option<Option<StdView>> = None;
        let mut toggle_proj = false;
        egui::Area::new(egui::Id::unique("view_buttons"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.right_top() + vec2(-8.0, 8.0))
            .pivot(Align2::RIGHT_TOP)
            .show(ui.ctx(), |ui| {
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(30, 34, 40, 225))
                    .stroke(Stroke::new(1.0, theme::BORDER))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::same(3))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 1.0;
                            for (icon, label, v) in [(Icon::ViewTop, "위", StdView::Top), (Icon::ViewFront, "앞", StdView::Front), (Icon::ViewRight, "오른쪽", StdView::Right), (Icon::ViewIso, "등각", StdView::Iso)] {
                                if icon_button(ui, icon, label).clicked() {
                                    action = Some(Some(v));
                                }
                            }
                            if icon_button(ui, Icon::Fit, "전체 보기").clicked() {
                                action = Some(None);
                            }
                            ui.separator();
                            let persp = self.camera.projection == Projection::Perspective;
                            if ui.selectable_label(persp, egui::RichText::new("원근").size(12.0)).on_hover_text("원근 / 평행 투영").clicked() {
                                toggle_proj = true;
                            }
                        });
                    });
            });
        match action {
            Some(Some(v)) => self.set_view(v, now),
            Some(None) => self.zoom_extents(now),
            None => {}
        }
        if toggle_proj {
            self.camera.projection = match self.camera.projection {
                Projection::Ortho => Projection::Perspective,
                Projection::Perspective => Projection::Ortho,
            };
        }
    }

    // --- dialogs -------------------------------------------------------------------

    fn dialogs(&mut self, ctx: &egui::Context) {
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

    fn shortcuts(&mut self, ctx: &egui::Context, now: f64) {
        let typing_elsewhere = self.renaming.is_some() || ctx.memory(|m| m.focused().is_some_and(|f| f != egui::Id::unique("cmdline")));
        let ctrl = Modifiers::COMMAND;
        let shift_ctrl = Modifiers::COMMAND | Modifiers::SHIFT;
        let consume = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if consume(shift_ctrl, Key::S) {
            self.save(true);
        }
        if consume(ctrl, Key::S) {
            self.save(false);
        }
        if consume(ctrl, Key::N) {
            self.request(Pending::New);
        }
        if consume(ctrl, Key::O) {
            self.request(Pending::Open);
        }
        if consume(shift_ctrl, Key::Z) || consume(ctrl, Key::Y) {
            self.s.redo();
        }
        if consume(ctrl, Key::Z) {
            self.s.undo();
        }
        if !typing_elsewhere {
            if consume(ctrl, Key::A) {
                self.s.select_all();
            }
            if self.cmd_text.is_empty() && consume(Modifiers::NONE, Key::Delete) {
                self.s.erase_selection();
            }
        }
        if consume(Modifiers::NONE, Key::Home) {
            self.zoom_extents(now);
        }
        if consume(Modifiers::NONE, Key::F3) {
            self.osnap = !self.osnap;
        }
        if consume(Modifiers::NONE, Key::F7) {
            self.grid = !self.grid;
        }
        if consume(Modifiers::NONE, Key::F8) {
            self.ortho = !self.ortho;
        }
        if self.pending.is_none() && self.open_error.is_none() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.cmd_text.clear();
            self.window_start = None;
            self.grip_dragging = false;
            self.s.escape();
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        self.follow_space();
        // Entering the block editor shows the whole block; leaving it
        // returns to the view of the drawing.
        match (self.s.block_edit.is_some(), self.outer_camera.is_some()) {
            (true, false) => {
                self.outer_camera = Some(self.camera.clone());
                self.fit_pending = true;
            }
            (false, true) => {
                self.camera = self.outer_camera.take().unwrap();
                self.anim = None;
            }
            _ => {}
        }
        if let Some(out) = self.capture.clone() {
            self.frames += 1;
            if self.frames == 30 {
                let c2 = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.resolution();
                    let bytes: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    if let Ok(f) = std::fs::File::create(&out) {
                        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
                        enc.set_color(png::ColorType::Rgba);
                        enc.set_depth(png::BitDepth::Eight);
                        if let Ok(mut wr) = enc.write_header() {
                            let _ = wr.write_image_data(&bytes);
                        }
                    }
                    c2.send_viewport_cmd(egui::ViewportCommand::Close);
                    c2.request_repaint();
                })));
            }
            ctx.request_repaint();
        }

        // Drag-and-drop a file onto the window.
        let dropped: Option<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| Some(f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty())));
        // Unsaved changes ask first, as with File > Open; while that question
        // is up, another drop is ignored.
        if let Some(p) = dropped.filter(|_| self.pending.is_none()) {
            self.request(Pending::OpenPath(p));
        }
        // Closing with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) && (self.s.modified || self.s.block_edit_changed()) && !self.close_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Pending::Close);
        }
        if self.close_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.shortcuts(&ctx, now);

        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(8, 2));
        egui::Panel::top("menu").frame(bar(theme::PANEL_DARK)).show(ui, |ui| self.menu_bar(ui, now));
        egui::Panel::top("ribbon").frame(bar(theme::PANEL).stroke(Stroke::new(1.0, theme::BORDER))).show(ui, |ui| self.ribbon(ui, now));
        egui::Panel::bottom("status").frame(bar(theme::PANEL_DARK).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("cmdline").frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 2))).show(ui, |ui| self.command_line(ui, now));
        egui::Panel::left("layers").resizable(true).default_size(230.0).frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| self.layer_panel(ui));
        egui::Panel::right("props").resizable(true).default_size(260.0).frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| self.properties_panel(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui, frame, now));
        self.dialogs(&ctx);

        let name = self.s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or("제목 없음".into());
        let editing = self.s.block_edit.as_ref().map(|b| format!(" [블록 편집: {}]", b.block.name)).unwrap_or_default();
        let title = format!("{}{}{} — 뚝딱캐드", name, if self.s.modified { " *" } else { "" }, editing);
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

// --- widgets -------------------------------------------------------------------------

fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str) -> bool {
    let r = ui.add(egui::Button::new(label).shortcut_text(shortcut).min_size(vec2(200.0, 0.0)));
    if r.clicked() {
        ui.close();
        true
    } else {
        false
    }
}

fn ribbon_group(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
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

fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, tip: &str) -> egui::Response {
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

fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, Color32::from_rgb(56, 61, 70));
    }
    icons::paint(ui.painter(), rect.shrink(4.0), icon, if resp.hovered() { Color32::WHITE } else { theme::TEXT });
    resp.on_hover_text(tip)
}

fn swatch(ui: &mut egui::Ui, c: Color) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
    let rgb = c.rgb();
    ui.painter().rect_filled(r, 3.0, Color32::from_rgb(rgb.0, rgb.1, rgb.2));
    ui.painter().rect_stroke(r, 3.0, Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Inside);
    resp
}

/// Colour swatch that opens a palette; returns the picked colour.
fn color_button(ui: &mut egui::Ui, c: Color, _small: bool) -> Option<Color> {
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

/// Display name of a linetype choice.
fn linetype_label(name: &str) -> String {
    if name.is_empty() || name.eq_ignore_ascii_case("BYLAYER") {
        "도면층별 (ByLayer)".into()
    } else if name.eq_ignore_ascii_case("BYBLOCK") {
        "블록별 (ByBlock)".into()
    } else if crate::linetype::is_continuous(name) {
        "실선 (Continuous)".into()
    } else {
        name.to_string()
    }
}

/// Draws a short sample of a dash pattern (solid for `None`).
fn linetype_sample(ui: &egui::Ui, r: egui::Rect, dashes: Option<&[f64]>, color: Color32) {
    let p = ui.painter();
    let y = r.center().y;
    let stroke = Stroke::new(1.4, color);
    let Some(d) = dashes.filter(|d| d.len() >= 2) else {
        p.line_segment([pos2(r.left(), y), pos2(r.right(), y)], stroke);
        return;
    };
    let period: f64 = d.iter().map(|x| x.abs()).sum();
    if period <= 0.0 {
        return;
    }
    // About two and a half repeats across the sample.
    let k = r.width() as f64 / (period * 2.5);
    let mut x = r.left() as f64;
    let mut i = 0;
    while x < r.right() as f64 {
        let len = d[i % d.len()];
        let w = len.abs() * k;
        if len > 0.0 {
            p.line_segment([pos2(x as f32, y), pos2(((x + w) as f32).min(r.right()), y)], stroke);
        } else if len == 0.0 {
            p.circle_filled(pos2(x as f32, y), 1.1, color);
        }
        x += w;
        i += 1;
        if i > 400 {
            break;
        }
    }
}

/// The linetypes to choose from: the drawing's, then the built-in ones it
/// does not have yet. Returns the name picked ("" = ByLayer).
fn linetype_list(ui: &mut egui::Ui, doc: &crate::doc::Document, current: Option<&str>, with_by: bool) -> Option<String> {
    let mut items: Vec<(String, String, Option<Vec<f64>>)> = Vec::new();
    if with_by {
        items.push((String::new(), linetype_label(""), None));
        items.push(("BYBLOCK".into(), linetype_label("BYBLOCK"), None));
    }
    items.push(("Continuous".into(), linetype_label("Continuous"), None));
    for lt in &doc.linetypes {
        items.push((lt.name.clone(), lt.name.clone(), Some(lt.dashes.clone())));
    }
    for lt in crate::linetype::standard() {
        if doc.linetype(&lt.name).is_none() {
            items.push((lt.name.clone(), lt.name.clone(), Some(lt.dashes.clone())));
        }
    }
    let mut picked = None;
    for (name, label, dashes) in items {
        let desc = doc.linetype(&name).map(|l| l.desc.clone()).or_else(|| crate::linetype::standard().into_iter().find(|l| l.name.eq_ignore_ascii_case(&name)).map(|l| l.desc)).unwrap_or_default();
        let on = current.is_some_and(|c| linetype_label(c).eq_ignore_ascii_case(&linetype_label(&name)));
        let r = ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(44.0, 14.0), Sense::hover());
            if !(name.is_empty() || name.eq_ignore_ascii_case("BYBLOCK")) {
                linetype_sample(ui, rect, dashes.as_deref(), theme::TEXT);
            }
            ui.selectable_label(on, label)
        });
        let resp = if desc.is_empty() { r.inner } else { r.inner.on_hover_text(desc) };
        if resp.clicked() {
            picked = Some(name);
        }
    }
    picked
}

/// A layer's linetype as a small sample that opens the list.
fn linetype_button(ui: &mut egui::Ui, doc: &crate::doc::Document, current: &str) -> Option<String> {
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 14.0), Sense::click());
    let col = if resp.hovered() { theme::TEXT } else { theme::TEXT_DIM };
    linetype_sample(ui, r.shrink2(vec2(1.0, 0.0)), doc.linetype(current).map(|l| l.dashes.as_slice()), col);
    let name = if crate::linetype::is_continuous(current) { "Continuous" } else { current };
    let resp = resp.on_hover_text(format!("선 종류: {} (눌러서 바꾸기)", linetype_label(name)));
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&resp).show(|ui| {
        ui.set_min_width(200.0);
        picked = linetype_list(ui, doc, Some(name), false);
        if picked.is_some() {
            ui.close();
        }
    });
    picked
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(egui::RichText::new(title).small().strong().color(theme::TEXT_DIM));
    ui.add_space(2.0);
}

fn chip(ui: &mut egui::Ui, on: &mut bool, label: &str, key: &str) {
    let text = egui::RichText::new(label).size(12.0).color(if *on { Color32::WHITE } else { theme::TEXT_DIM });
    let r = ui.add(egui::Button::new(text).fill(if *on { theme::ACCENT_DIM } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, if *on { theme::ACCENT } else { theme::BORDER })).corner_radius(10));
    if r.on_hover_text(format!("{label} 켜기/끄기 ({key})")).clicked() {
        *on = !*on;
    }
}

fn tooltip_box(p: &egui::Painter, at: Pos2, text: &str, color: Color32) {
    let galley = p.layout_no_wrap(text.to_string(), FontId::proportional(12.0), color);
    let r = Rect::from_min_size(at, galley.size() + vec2(10.0, 6.0));
    p.rect_filled(r, 4.0, Color32::from_rgba_unmultiplied(22, 25, 30, 235));
    p.rect_stroke(r, 4.0, Stroke::new(1.0, theme::BORDER), StrokeKind::Inside);
    p.galley(at + vec2(5.0, 3.0), galley, color);
}

fn draw_crosshair(p: &egui::Painter, rect: Rect, at: Pos2, point_mode: bool) {
    let faint = Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 225, 235, 60));
    let strong = Stroke::new(1.0, Color32::from_rgb(235, 238, 245));
    // Guide lines across the view, leaving the middle to the mouse cursor.
    let gap = 14.0;
    p.hline(rect.left()..=at.x - gap, at.y, faint);
    p.hline(at.x + gap..=rect.right(), at.y, faint);
    p.vline(at.x, rect.top()..=at.y - gap, faint);
    p.vline(at.x, at.y + gap..=rect.bottom(), faint);
    if !point_mode {
        p.rect_stroke(Rect::from_center_size(at, vec2(10.0, 10.0)), 0.0, strong, StrokeKind::Middle);
    }
}

fn draw_snap_marker(p: &egui::Painter, c: Pos2, kind: SnapKind) {
    let s = 7.0;
    let st = Stroke::new(2.0, theme::SNAP);
    match kind {
        SnapKind::End => {
            p.rect_stroke(Rect::from_center_size(c, vec2(2.0 * s, 2.0 * s)), 0.0, st, StrokeKind::Middle);
        }
        SnapKind::Mid => {
            p.add(Shape::closed_line(vec![c + vec2(0.0, -s), c + vec2(s, s * 0.8), c + vec2(-s, s * 0.8)], st));
        }
        SnapKind::Center => {
            p.circle_stroke(c, s, st);
        }
        SnapKind::Quadrant => {
            p.add(Shape::closed_line(vec![c + vec2(0.0, -s), c + vec2(s, 0.0), c + vec2(0.0, s), c + vec2(-s, 0.0)], st));
        }
        SnapKind::Intersection => {
            p.line_segment([c + vec2(-s, -s), c + vec2(s, s)], st);
            p.line_segment([c + vec2(-s, s), c + vec2(s, -s)], st);
        }
        SnapKind::Perpendicular => {
            p.line_segment([c + vec2(-s, s), c + vec2(s, s)], st);
            p.line_segment([c + vec2(-s, s), c + vec2(-s, -s)], st);
            p.add(Shape::line(vec![c + vec2(-s, 0.0), c + vec2(0.0, 0.0), c + vec2(0.0, s)], st));
        }
        SnapKind::Node => {
            p.circle_stroke(c, s, st);
            p.line_segment([c + vec2(-s * 0.7, -s * 0.7), c + vec2(s * 0.7, s * 0.7)], st);
            p.line_segment([c + vec2(-s * 0.7, s * 0.7), c + vec2(s * 0.7, -s * 0.7)], st);
        }
        SnapKind::Insertion => {
            let h = s * 0.6;
            p.add(Shape::closed_line(
                vec![c + vec2(-s, -s), c + vec2(h * 0.2, -s), c + vec2(h * 0.2, -h * 0.2), c + vec2(s, -h * 0.2), c + vec2(s, s), c + vec2(-h * 0.2, s), c + vec2(-h * 0.2, h * 0.2), c + vec2(-s, h * 0.2)],
                st,
            ));
        }
        SnapKind::Nearest => {
            p.add(Shape::closed_line(vec![c + vec2(-s, -s), c + vec2(s, -s), c + vec2(-s, s), c + vec2(s, s)], st));
        }
    }
}

fn draw_axis_triad(p: &egui::Painter, rect: Rect, cam: &Camera) {
    let c = rect.left_bottom() + vec2(46.0, -46.0);
    p.circle_filled(c, 34.0, Color32::from_rgba_unmultiplied(20, 23, 28, 150));
    let (r, u, b) = (cam.right(), cam.up(), cam.back());
    let mut axes = [(DVec3::X, "X", Color32::from_rgb(235, 90, 90)), (DVec3::Y, "Y", Color32::from_rgb(110, 210, 110)), (DVec3::Z, "Z", Color32::from_rgb(100, 150, 255))];
    // Far axes first.
    axes.sort_by(|a, b2| a.0.dot(b).total_cmp(&b2.0.dot(b)));
    for (axis, name, col) in axes {
        let d = vec2(axis.dot(r) as f32, -axis.dot(u) as f32) * 24.0;
        p.line_segment([c, c + d], Stroke::new(2.0, col));
        p.circle_filled(c + d * 1.22, 7.5, col.gamma_multiply(0.85));
        p.text(c + d * 1.22, Align2::CENTER_CENTER, name, FontId::proportional(10.0), Color32::from_rgb(20, 22, 26));
    }
}

/// Compact number: up to 4 decimals, trailing zeros trimmed.
pub fn fmt(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

fn fmt4(v: f64) -> String {
    format!("{v:.4}")
}

/// Whether the running command belongs to a ribbon button
/// ("선형 치수" runs under the button "선형").
fn is_active(active: Option<&str>, label: &str) -> bool {
    active.is_some_and(|a| a == label || a.strip_suffix(" 치수") == Some(label) || (a == "블록" && label == "만들기"))
}
