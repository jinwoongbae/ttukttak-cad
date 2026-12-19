//! Drawing tabs: each open drawing keeps its own document, undo, view and
//! panels; switching swaps them in and out of the window.

use super::*;

/// A drawing not on screen, with everything that belongs to it.
pub(super) struct Tab {
    s: Session,
    report: LoadReport,
    camera: Camera,
    space_cams: std::collections::HashMap<Option<usize>, Camera>,
    cam_space: Option<usize>,
    anim: Option<(Camera, Camera, f64)>,
    fit_pending: bool,
    hover: Option<usize>,
    snap: Option<Snap>,
    cursor: Option<DVec3>,
    window_start: Option<Pos2>,
    hot_grip: Option<(usize, usize)>,
    grip_dragging: bool,
    layers: crate::widgets::layer_panel::LayerPanel,
    sheets: crate::features::layout::ui::SheetTabs,
    outer_camera: Option<Camera>,
    text_edit: crate::features::text::ui::TextEditor,
}

impl Tab {
    /// A new, empty drawing.
    pub(super) fn fresh() -> Tab {
        let mut s = Session::new(commands::by_name);
        s.info("새 도면");
        Tab {
            s,
            report: LoadReport::default(),
            camera: Camera { view_height: 400.0, ..Camera::default() },
            space_cams: Default::default(),
            cam_space: None,
            anim: None,
            fit_pending: false,
            hover: None,
            snap: None,
            cursor: None,
            window_start: None,
            hot_grip: None,
            grip_dragging: false,
            layers: Default::default(),
            sheets: Default::default(),
            outer_camera: None,
            text_edit: Default::default(),
        }
    }
}

/// The name shown on a drawing's tab.
fn tab_name(s: &Session) -> String {
    s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "제목 없음".into())
}

fn dirty(s: &Session) -> bool {
    s.modified || s.block_edit_changed()
}

impl App {
    /// Trades the drawing on screen for `t`.
    fn swap(&mut self, t: &mut Tab) {
        std::mem::swap(&mut self.s, &mut t.s);
        std::mem::swap(&mut self.report, &mut t.report);
        std::mem::swap(&mut self.camera, &mut t.camera);
        std::mem::swap(&mut self.space_cams, &mut t.space_cams);
        std::mem::swap(&mut self.cam_space, &mut t.cam_space);
        std::mem::swap(&mut self.anim, &mut t.anim);
        std::mem::swap(&mut self.fit_pending, &mut t.fit_pending);
        std::mem::swap(&mut self.hover, &mut t.hover);
        std::mem::swap(&mut self.snap, &mut t.snap);
        std::mem::swap(&mut self.cursor, &mut t.cursor);
        std::mem::swap(&mut self.window_start, &mut t.window_start);
        std::mem::swap(&mut self.hot_grip, &mut t.hot_grip);
        std::mem::swap(&mut self.grip_dragging, &mut t.grip_dragging);
        std::mem::swap(&mut self.layers, &mut t.layers);
        std::mem::swap(&mut self.sheets, &mut t.sheets);
        std::mem::swap(&mut self.outer_camera, &mut t.outer_camera);
        std::mem::swap(&mut self.text_edit, &mut t.text_edit);
        // The picture on the card belongs to the other drawing: draw it again.
        self.uploaded = (u64::MAX, u64::MAX, 0.0);
        // Fonts and pictures named relative to the drawing are looked up beside it.
        crate::entities::drawing::text::set_drawing_dir(self.s.path.as_deref().and_then(Path::parent));
    }

    pub(super) fn switch_to(&mut self, i: usize) {
        if i == self.cur || i >= self.tabs.len() {
            return;
        }
        let Some(mut next) = self.tabs[i].take() else { return };
        self.swap(&mut next);
        self.tabs[self.cur] = Some(next);
        self.cur = i;
    }

    /// A new empty drawing in a tab right of the one on screen.
    pub(super) fn new_tab(&mut self) {
        let mut t = Tab::fresh();
        self.swap(&mut t);
        self.tabs[self.cur] = Some(t);
        self.tabs.insert(self.cur + 1, None);
        self.cur += 1;
    }

    /// The drawing on screen is a new one nobody has drawn in.
    pub(super) fn untouched(&self) -> bool {
        self.s.path.is_none() && !dirty(&self.s) && self.s.doc.entities.is_empty()
    }

    /// The tab showing this file, if one does.
    pub(super) fn tab_of(&self, path: &Path) -> Option<usize> {
        let canon = path.canonicalize().ok();
        let same = |s: &Session| s.path.as_deref().is_some_and(|q| q == path || (canon.is_some() && q.canonicalize().ok() == canon));
        (0..self.tabs.len()).find(|&i| match &self.tabs[i] {
            Some(t) => same(&t.s),
            None => same(&self.s),
        })
    }

    /// Closes a tab, asking first when it has unsaved changes.
    pub(super) fn close_tab(&mut self, i: usize) {
        self.switch_to(i);
        if dirty(&self.s) {
            self.pending = Some(Pending::CloseTab);
        } else {
            self.close_now();
        }
    }

    /// Closes the tab on screen; the last one becomes an empty drawing.
    pub(super) fn close_now(&mut self) {
        if self.tabs.len() == 1 {
            self.swap(&mut Tab::fresh());
            return;
        }
        self.tabs.remove(self.cur);
        self.cur = self.cur.min(self.tabs.len() - 1);
        if let Some(mut t) = self.tabs[self.cur].take() {
            self.swap(&mut t);
        }
    }

    /// A tab with unsaved changes (the one on screen first).
    pub(super) fn first_dirty(&self) -> Option<usize> {
        if dirty(&self.s) {
            return Some(self.cur);
        }
        self.tabs.iter().position(|t| t.as_ref().is_some_and(|t| dirty(&t.s)))
    }

    pub(super) fn tab_bar(&mut self, ui: &mut egui::Ui) {
        use crate::widgets::tab_bar::{self, Action, Tab as Shown};
        let tabs: Vec<Shown> = self
            .tabs
            .iter()
            .map(|t| {
                let s = t.as_ref().map_or(&self.s, |t| &t.s);
                Shown { name: tab_name(s), dirty: dirty(s), path: s.path.clone() }
            })
            .collect();
        match tab_bar::show(ui, &tabs, self.cur) {
            Some(Action::Close(i)) => self.close_tab(i),
            Some(Action::Switch(i)) => self.switch_to(i),
            Some(Action::New) => self.new_tab(),
            None => {}
        }
    }
}
