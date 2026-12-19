//! Main window: menu, ribbon, layer and property panels, command line,
//! status bar and the interactive 3D viewport.

pub mod commands;
mod command_line;
mod dialogs;
mod files;
pub mod describe;
pub mod headless;
pub mod mcp;
pub mod script;
mod ribbon;
mod status_bar;
mod tabs;
mod view;
mod viewport;
#[cfg(test)]
mod tests;

use crate::shared::lib::camera::{Camera, Projection, StdView};
use crate::entities::drawing::model::Geom;
use crate::entities::drawing::api::dxf::LoadReport;
use crate::entities::drawing::geom;
use crate::entities::drawing::pick::{self, Projector, Snap, SnapKind};
use crate::entities::drawing::render::{self, Viewport, WorldLine};
use crate::entities::session::{LogKind, Session};
use crate::features::modify::model::GripCmd;
use crate::shared::ui::icons::Icon;
use crate::shared::ui::theme;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, Modifiers, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2, pos2, vec2};
use eframe::wgpu;
use glam::{DVec2, DVec3};
use std::path::{Path, PathBuf};
use crate::entities::drawing::ui::color::*;
use crate::shared::lib::format::*;
use crate::shared::ui::controls::*;

const APERTURE: f64 = 10.0;
const GRIP_SIZE: f32 = 8.0;

#[derive(Clone, PartialEq)]
enum Pending {
    New,
    Open,
    /// A drawing dropped onto the window.
    OpenPath(PathBuf),
    /// Closing the window (asked for each drawing with changes in turn).
    Close,
    /// Closing the tab on screen.
    CloseTab,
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
    layers: crate::widgets::layer_panel::LayerPanel,
    /// A sheet tab being renamed.
    sheets: crate::features::layout::ui::SheetTabs,
    title: String,
    /// Development aid: a fixed cursor position (fractions of the
    /// viewport) used when the real pointer is elsewhere.
    demo_cursor: Option<(f32, f32)>,
    /// The drawing's view while a block is open in the block editor.
    outer_camera: Option<Camera>,
    /// Text being edited in the editor window: (entity, contents).
    text_edit: crate::features::text::ui::TextEditor,
    /// `--capture`: save a frame here, then quit.
    pub capture: Option<PathBuf>,
    frames: u32,
    /// Every open drawing; the one on screen is None (its state is in the fields above).
    tabs: Vec<Option<tabs::Tab>>,
    cur: usize,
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
                } else if let Some(i) = line.strip_prefix("#edit ").and_then(|i| i.trim().parse::<usize>().ok()) {
                    // `#edit N`: the words of text object N, in its window.
                    if let Some(Geom::Text(t)) = self.s.doc.entities.get(i).map(|e| &e.geom) {
                        let text = t.text.clone();
                        self.text_edit.open(i, text);
                    }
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
            s: Session::new(commands::by_name),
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
            layers: Default::default(),
            sheets: Default::default(),
            title: String::new(),
            demo_cursor: None,
            outer_camera: None,
            text_edit: Default::default(),
            capture: None,
            frames: 0,
            tabs: vec![None],
            cur: 0,
        };
        app.s.info("뚝딱캐드에 오신 것을 환영합니다. 명령을 입력하거나 위의 도구를 누르세요. (예: L = 선, C = 원)");
        if let Some(p) = open {
            app.open_path(&p);
        }
        app
    }

    // --- files ---------------------------------------------------------------

    // --- view ----------------------------------------------------------------

    // --- top: menu + ribbon ----------------------------------------------------

    // --- side panels -----------------------------------------------------------

    // --- bottom: command line and status bar -----------------------------------

    // --- viewport ----------------------------------------------------------------

    // --- dialogs -------------------------------------------------------------------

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
        // Closing with unsaved changes asks first, each drawing in turn.
        if ctx.input(|i| i.viewport().close_requested())
            && self.pending.is_none()
            && let Some(i) = self.first_dirty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.switch_to(i);
            self.pending = Some(Pending::Close);
        }
        if self.close_confirmed {
            // That drawing is dealt with: try again (the next one asks, or the window closes).
            self.close_confirmed = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.shortcuts(&ctx, now);

        let bar = |fill| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(8, 2));
        egui::Panel::top("menu").frame(bar(theme::PANEL_DARK)).show(ui, |ui| self.menu_bar(ui, now));
        egui::Panel::top("ribbon").frame(bar(theme::PANEL).stroke(Stroke::new(1.0, theme::BORDER))).show(ui, |ui| self.ribbon(ui, now));
        egui::Panel::top("tabs").frame(egui::Frame::new().fill(theme::PANEL_DARK).stroke(Stroke::new(1.0, theme::BORDER)).inner_margin(egui::Margin::symmetric(0, 1))).show(ui, |ui| self.tab_bar(ui));
        egui::Panel::bottom("status").frame(bar(theme::PANEL_DARK).inner_margin(egui::Margin::symmetric(8, 4))).show(ui, |ui| self.status_bar(ui));
        egui::Panel::bottom("cmdline").frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 2))).show(ui, |ui| self.command_line(ui, now));
        egui::Panel::left("layers").resizable(true).default_size(230.0).frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| self.layers.show(ui, &mut self.s));
        egui::Panel::right("props").resizable(true).default_size(260.0).frame(bar(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4))).show(ui, |ui| crate::widgets::properties::show(ui, &mut self.s, self.camera.view_height));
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

