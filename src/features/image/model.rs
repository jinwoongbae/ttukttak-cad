//! Pictures in the drawing: attached images and wipeouts.

use crate::entities::drawing::model::Geom;
use glam::DVec3;
use crate::entities::session::command::*;

/// A wipeout: an area in the background colour, by its corners.
#[derive(Default)]
pub struct WipeoutCmd {
    pts: Vec<DVec3>,
}

impl Command for WipeoutCmd {
    fn name(&self) -> &'static str {
        "가림 영역"
    }
    fn prompt(&self) -> String {
        match self.pts.len() {
            0 => "첫 번째 점 지정:".into(),
            1 | 2 => "다음 점 지정:".into(),
            _ => "다음 점 지정 [명령 취소(U)] <Enter: 닫고 끝>:".into(),
        }
    }
    fn base(&self) -> Option<DVec3> {
        self.pts.last().copied()
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match inp {
            Input::Point(p) => {
                if self.pts.last().is_none_or(|q| q.distance(p) > 1e-9) {
                    self.pts.push(p);
                }
                Step::Continue
            }
            Input::Text(t) if t == "U" => {
                self.pts.pop();
                Step::Continue
            }
            Input::Enter if self.pts.len() >= 3 => Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Wipeout(std::mem::take(&mut self.pts))))], false),
            Input::Enter if self.pts.is_empty() => Step::Done,
            Input::Enter => Step::Message("점이 세 개 이상 있어야 합니다.".into()),
            _ => Step::Message("점을 지정하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        let mut pts = self.pts.clone();
        pts.push(c);
        if pts.len() < 2 {
            return Vec::new();
        }
        let verts = pts.into_iter().map(|pos| crate::entities::drawing::model::PolyVertex { pos, bulge: 0.0 }).collect();
        vec![Geom::Polyline { verts, normal: DVec3::Z, closed: true }]
    }
}

/// Links a picture: its file, where its lower-left corner goes, its width.
#[derive(Default)]
pub struct ImageCmd {
    file: Option<(String, [f64; 2])>,
    at: Option<DVec3>,
}

impl ImageCmd {
    fn image(&self, pos: DVec3, width: f64) -> Option<Geom> {
        let (path, size) = self.file.clone()?;
        let k = width / size[0];
        Some(Geom::Image(Box::new(crate::entities::drawing::model::Image { path, pos, u: DVec3::X * k, v: DVec3::Y * k, size, clip: None, ole: None, underlay: None })))
    }
}

impl Command for ImageCmd {
    fn name(&self) -> &'static str {
        "이미지"
    }
    fn file_first(&self) -> Option<(&'static str, &'static [&'static str])> {
        Some(("이미지", &["png", "jpg", "jpeg", "bmp", "tif", "tiff", "gif"]))
    }
    fn prompt(&self) -> String {
        match (&self.file, self.at) {
            (None, _) => "이미지 파일 경로 (PNG, JPG, BMP, TIF, GIF):".into(),
            (Some(_), None) => "삽입점 (왼쪽 아래 모서리) 지정:".into(),
            (Some((_, s)), Some(_)) => format!("폭 지정 <{}>:", s[0]),
        }
    }
    fn wants_text(&self) -> bool {
        self.file.is_none()
    }
    fn wants_number(&self) -> bool {
        self.at.is_some()
    }
    fn base(&self) -> Option<DVec3> {
        self.at
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (&self.file, self.at, inp) {
            (None, _, Input::Raw(t) | Input::Text(t)) => {
                let path = t.trim().trim_matches('"').to_string();
                if path.is_empty() {
                    return Step::Done;
                }
                match image::image_dimensions(&path) {
                    Ok((w, h)) => {
                        // Kept as a full path, so the drawing finds it from anywhere.
                        let full = std::fs::canonicalize(&path).map(|p| p.to_string_lossy().trim_start_matches(r"\\?\").to_string()).unwrap_or(path);
                        self.file = Some((full, [w as f64, h as f64]));
                        Step::Continue
                    }
                    Err(e) => Step::Message(format!("이미지를 읽을 수 없습니다: {e}")),
                }
            }
            (None, _, Input::Enter) => Step::Done,
            (Some(_), None, Input::Point(p)) => {
                self.at = Some(p);
                Step::Continue
            }
            (Some((_, s)), Some(at), inp) => {
                let width = match inp {
                    Input::Enter => s[0],
                    Input::Number(w) if w > 0.0 => w,
                    Input::Point(p) => (p - at).length(),
                    _ => return Step::Message("양수인 폭을 입력하세요.".into()),
                };
                match self.image(at, width) {
                    Some(g) if width > 0.0 => Step::Commit(vec![Op::Add(ctx.new_entity(g))], false),
                    _ => Step::Message("양수인 폭을 입력하세요.".into()),
                }
            }
            _ => Step::Message("값을 입력하세요.".into()),
        }
    }
    fn preview(&self, c: DVec3, _: &Ctx) -> Vec<Geom> {
        let Some((_, s)) = &self.file else { return Vec::new() };
        let (pos, width) = match self.at {
            None => (c, s[0]),
            Some(at) => (at, (c - at).length().max(1e-9)),
        };
        let h = width * s[1] / s[0];
        let verts = [pos, pos + DVec3::X * width, pos + DVec3::new(width, h, 0.0), pos + DVec3::Y * h].into_iter().map(|pos| crate::entities::drawing::model::PolyVertex { pos, bulge: 0.0 }).collect();
        vec![Geom::Polyline { verts, normal: DVec3::Z, closed: true }]
    }
}
