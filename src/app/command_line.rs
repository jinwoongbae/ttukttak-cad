//! The command line and keyboard shortcuts.

use super::*;

impl App {
    pub(super) fn run(&mut self, cmd: &str) {
        self.cmd_text.clear();
        // Images: pick the file in a dialog, then place it.
        if let Some((what, exts)) = commands::by_name(cmd).and_then(|c| c.file_first()) {
            let Some(p) = rfd::FileDialog::new().add_filter(what, exts).pick_file() else { return };
            self.s.start(cmd);
            self.s.submit(&p.to_string_lossy());
            return;
        }
        self.s.start(cmd);
    }

    /// Text typed into the command line.
    pub(super) fn submit(&mut self, text: &str, now: f64) {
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
            // Typed commands that start from a file also get the dialog.
            if commands::by_name(t).is_some_and(|c| c.file_first().is_some()) {
                self.run(t);
                return;
            }
        }
        self.s.submit(t);
    }

    pub(super) fn command_line(&mut self, ui: &mut egui::Ui, now: f64) {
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
            if ui.ctx().memory(|m| m.focused().is_none()) && self.pending.is_none() && self.open_error.is_none() && !self.layers.is_renaming() && !self.text_edit.is_open() {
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

    pub(super) fn shortcuts(&mut self, ctx: &egui::Context, now: f64) {
        let typing_elsewhere = self.layers.is_renaming() || ctx.memory(|m| m.focused().is_some_and(|f| f != egui::Id::unique("cmdline")));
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
        if consume(ctrl, Key::W) {
            self.close_tab(self.cur);
        }
        // Ctrl+Tab / Ctrl+Shift+Tab: the next or previous drawing.
        if self.tabs.len() > 1 {
            let n = self.tabs.len();
            if consume(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
                self.switch_to((self.cur + n - 1) % n);
            } else if consume(Modifiers::CTRL, Key::Tab) {
                self.switch_to((self.cur + 1) % n);
            }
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
