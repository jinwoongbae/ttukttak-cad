//! The drawing area: drawing, the cursor, snaps, grips, the block editor bar.

use super::*;
use crate::entities::session::command::PreviewLook;

impl App {
    pub(super) fn viewport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, now: f64) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let size_px = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];
        let aspect = rect.width().max(1.0) as f64 / rect.height().max(1.0) as f64;
        self.view_aspect = aspect;

        self.camera_step(&ctx, now);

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

        let navigating = self.navigate(ui, &resp, rect, aspect, now);

        let normal = self.work_normal();
        let proj = Projector::new(self.viewport.as_ref().unwrap().view_proj(&self.camera, aspect), DVec2::new(rect.min.x as f64, rect.min.y as f64), DVec2::new(rect.width() as f64, rect.height() as f64));
        self.s.normal = normal;

        let demo = self.demo_cursor.map(|(fx, fy)| rect.min + vec2(rect.width() * fx, rect.height() * fy));
        let hover_pos = demo.or(resp.hover_pos()).filter(|_| !navigating);
        let cursor = self.track_cursor(&proj, hover_pos, normal);
        self.clicks(ui, &resp, &proj, cursor);

        // --- GPU render
        let top = self.overlay_lines(&proj, cursor);
        let vp = self.viewport.as_mut().unwrap();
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
        self.draw_selection_marks(ui, &painter, &proj, hover_pos);
        self.draw_cursor_marks(&ctx, &painter, &proj, rect, hover_pos, cursor, normal);
        if self.s.block_edit.is_some() && crate::features::block::ui::edit_bar(ui, &mut self.s, rect) {
            self.run("BASE");
        }
        if self.s.doc.entities.is_empty() && self.s.cmd.is_none() && self.s.block_edit.is_none() {
            empty_notice(&painter, rect);
        }
        self.view_buttons(ui, rect, now);
        if self.s.cmd.is_some() || hover_pos.is_some() {
            ctx.request_repaint();
        }
    }

    /// A fit waiting for the view's size, and the animated move to a view.
    fn camera_step(&mut self, ctx: &egui::Context, now: f64) {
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
    }

    /// Middle drag pans, right drag (or Shift+middle) orbits, the wheel zooms
    /// at the pointer; double-clicks fit, edit a text or open a block.
    /// True while the view is being moved.
    fn navigate(&mut self, ui: &egui::Ui, resp: &egui::Response, rect: Rect, aspect: f64, now: f64) -> bool {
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
                Geom::Text(t) => self.text_edit.open(i, t.text.clone()),
                Geom::Insert(ins) if !ins.block.name.starts_with('*') => {
                    let name = ins.block.name.clone();
                    self.s.begin_block_edit(&name);
                }
                _ => {}
            }
        }
        navigating
    }

    /// The point under the mouse on the work plane, with snaps and ortho;
    /// also what is under it and which grip is hot.
    fn track_cursor(&mut self, proj: &Projector, hover_pos: Option<Pos2>, normal: DVec3) -> Option<DVec3> {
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
        cursor
    }

    /// Clicks and drags: points, picks, grips, selection by click or window,
    /// right click as Enter.
    fn clicks(&mut self, ui: &egui::Ui, resp: &egui::Response, proj: &Projector, cursor: Option<DVec3>) {
        let idle_or_selecting = self.s.cmd.is_none() || self.s.selecting;
        if resp.drag_started_by(egui::PointerButton::Primary) {
            if let (Some((e, k)), true) = (self.hot_grip, self.s.cmd.is_none()) {
                self.s.start_cmd(Box::new(GripCmd::new(&self.s.doc, e, k)));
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
                self.s.feed(crate::entities::session::command::Input::Pick(self.hover, at));
            } else if let (Some((e, k)), true) = (self.hot_grip, self.s.cmd.is_none()) {
                self.s.start_cmd(Box::new(GripCmd::new(&self.s.doc, e, k)));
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
    }

    /// Lines drawn over the drawing: the object under the mouse, what the
    /// command works on, and its preview (trim in red, hatch in blue).
    fn overlay_lines(&self, proj: &Projector, cursor: Option<DVec3>) -> Vec<WorldLine> {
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
        let look = self.s.preview_look();
        let trimming = look == PreviewLook::Removes;
        let hatching = look == PreviewLook::Fills;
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
        top
    }

    /// Grips of the selection, and the selection window being dragged.
    fn draw_selection_marks(&self, ui: &egui::Ui, painter: &egui::Painter, proj: &Projector, hover_pos: Option<Pos2>) {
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
    }

    /// The snap marker, crosshair, distance and angle, the axis triad, and
    /// the block's base point in the block editor.
    #[allow(clippy::too_many_arguments)]
    fn draw_cursor_marks(&self, ctx: &egui::Context, painter: &egui::Painter, proj: &Projector, rect: Rect, hover_pos: Option<Pos2>, cursor: Option<DVec3>, normal: DVec3) {
        let to_pos = |q: DVec2| pos2(q.x as f32, q.y as f32);
        if let Some(sn) = self.snap
            && let Some(q) = proj.to_screen(sn.p)
        {
            draw_snap_marker(painter, to_pos(q), sn.kind);
            let label_pos = to_pos(q) + vec2(12.0, 12.0);
            tooltip_box(painter, label_pos, sn.kind.label(), theme::SNAP);
        }
        if let Some(hp) = hover_pos {
            // The system's own crosshair: always where the mouse is, even
            // when a frame is late. Ours adds the guide lines and pick box.
            ctx.set_cursor_icon(CursorIcon::Crosshair);
            draw_crosshair(painter, rect, hp, self.s.wants_point());
            // Dynamic input: distance and angle from the base point.
            if let (Some(b), Some(c)) = (self.s.base(), cursor)
                && self.snap.is_none_or(|_| true)
            {
                let d = c - b;
                let (ax, ay) = geom::plane_axes(normal);
                let ang = d.dot(ay).atan2(d.dot(ax)).to_degrees().rem_euclid(360.0);
                let text = format!("{}  <  {}°", fmt(d.length()), fmt(ang));
                let off = if self.snap.is_some() { vec2(16.0, 32.0) } else { vec2(18.0, 18.0) };
                tooltip_box(painter, hp + off, &text, theme::TEXT);
            }
        }
        draw_axis_triad(painter, rect, &self.camera);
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
    }
}

/// "빈 도면입니다", and how to start.
fn empty_notice(painter: &egui::Painter, rect: Rect) {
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
