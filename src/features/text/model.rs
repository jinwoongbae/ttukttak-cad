//! Text: placing lines of text.

use crate::entities::drawing::model::Geom;
use crate::entities::drawing::geom;
use glam::DVec3;
use crate::entities::session::command::*;

/// Single-line text, line after line (AutoCAD DTEXT).
#[derive(Default)]
pub struct TextCmd {
    pos: Option<DVec3>,
    height: Option<f64>,
    rotation: Option<f64>,
    lines: usize,
}

impl TextCmd {
    fn line_pos(&self, normal: DVec3) -> Option<DVec3> {
        let (p, h, r) = (self.pos?, self.height?, self.rotation?);
        let (ox, oy) = crate::entities::drawing::model::ocs_axes(normal);
        let x = ox * r.cos() + oy * r.sin();
        let y = normal.cross(x);
        Some(p - y * h * crate::entities::drawing::text::LINE_SPACING * self.lines as f64)
    }
}

impl Command for TextCmd {
    fn name(&self) -> &'static str {
        "문자"
    }
    fn prompt(&self) -> String {
        match (self.pos, self.height, self.rotation) {
            (None, ..) => "시작점 지정".into(),
            (_, None, _) => "높이 지정 <Enter: 현재 값>".into(),
            (_, _, None) => "회전 각도 <0>".into(),
            _ if self.lines == 0 => "문자 입력 (Enter: 다음 줄, 빈 줄 Enter: 끝)".into(),
            _ => "다음 줄 입력 (빈 줄 Enter: 끝)".into(),
        }
    }
    fn wants_number(&self) -> bool {
        self.pos.is_some() && (self.height.is_none() || self.rotation.is_none())
    }
    fn wants_text(&self) -> bool {
        self.rotation.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        if self.rotation.is_none() { self.pos } else { None }
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        if self.pos.is_none() {
            return match inp {
                Input::Point(p) => {
                    self.pos = Some(p);
                    Step::Continue
                }
                Input::Enter => Step::Done,
                _ => Step::Message("문자를 놓을 점을 지정하세요.".into()),
            };
        }
        if self.height.is_none() {
            let h = match inp {
                Input::Number(v) => v,
                Input::Point(p) => p.distance(self.pos.unwrap()),
                Input::Enter => default_text_height(ctx.doc),
                _ => return Step::Message("높이를 숫자로 입력하세요.".into()),
            };
            if h <= 0.0 {
                return Step::Message("높이는 0보다 커야 합니다.".into());
            }
            *LAST_TEXT_HEIGHT.lock().unwrap() = Some(h);
            self.height = Some(h);
            return Step::Continue;
        }
        if self.rotation.is_none() {
            let r = match inp {
                Input::Number(v) => v.to_radians(),
                Input::Point(p) => geom::angle_in_plane(self.pos.unwrap(), ctx.normal, p),
                Input::Enter => 0.0,
                _ => return Step::Message("각도를 숫자로 입력하세요.".into()),
            };
            self.rotation = Some(r);
            return Step::Continue;
        }
        let text = match inp {
            Input::Raw(t) | Input::Text(t) => t,
            Input::Number(v) => v.to_string(),
            Input::Enter => return Step::Done,
            Input::Point(p) => {
                // A click starts a new block of text there.
                self.pos = Some(p);
                self.lines = 0;
                return Step::Continue;
            }
            Input::Pick(..) => return Step::Continue,
        };
        if text.is_empty() {
            return Step::Done;
        }
        let Some(at) = self.line_pos(ctx.normal) else { return Step::Done };
        let style = ctx.doc.current_text_style();
        let mut t = crate::entities::drawing::model::Text::new(text, at, self.height.unwrap(), &style);
        t.normal = ctx.normal;
        t.rotation = self.rotation.unwrap();
        self.lines += 1;
        Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Text(Box::new(t))))], true)
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        match (self.pos, self.height, self.rotation) {
            (Some(p), None, _) | (Some(p), Some(_), None) => vec![line(p, cursor)],
            (Some(_), Some(h), Some(r)) => {
                // Text cursor at the next line's start.
                let Some(at) = self.line_pos(ctx.normal) else { return Vec::new() };
                let (ox, oy) = crate::entities::drawing::model::ocs_axes(ctx.normal);
                let x = ox * r.cos() + oy * r.sin();
                let y = ctx.normal.cross(x);
                vec![line(at - y * h * 0.2, at + y * h * 1.1), line(at, at + x * h * 0.7)]
            }
            _ => Vec::new(),
        }
    }
}
