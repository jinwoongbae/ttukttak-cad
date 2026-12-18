//! Hatching an area.

use crate::entities::drawing::model::{Document, Geom};
use glam::DVec3;
use crate::entities::session::command::*;

pub struct HatchSettings {
    pattern: String,
    scale: Option<f64>,
    angle: f64,
}

pub static HATCH: std::sync::Mutex<HatchSettings> = std::sync::Mutex::new(HatchSettings { pattern: String::new(), scale: None, angle: 0.0 });

pub fn hatch_settings(doc: &Document) -> (String, f64, f64) {
    let h = HATCH.lock().unwrap();
    let pattern = if h.pattern.is_empty() { "ANSI31".to_string() } else { h.pattern.clone() };
    // Pattern spacing tied to the drawing's text size by default.
    let scale = h.scale.unwrap_or_else(|| doc.suggested_text_height() / 2.5);
    (pattern, scale, h.angle)
}

#[derive(Default)]
pub struct HatchCmd {
    /// Waiting for: 1 pattern name, 2 scale, 3 angle.
    option: u8,
    /// The drawing's areas, worked out once and reused while the cursor
    /// moves (keyed by entity count and plane height).
    regions: std::sync::Mutex<Option<(usize, u64, std::sync::Arc<crate::entities::drawing::hatch::Regions>)>>,
}

impl HatchCmd {
    fn boundary(&self, p: DVec3, ctx: &Ctx) -> Option<Vec<Vec<DVec3>>> {
        let z = p.dot(ctx.normal);
        let key = (ctx.doc.entities.len(), z.to_bits());
        let regions = {
            let mut cache = self.regions.lock().unwrap();
            match cache.as_ref() {
                Some((n, zb, r)) if (*n, *zb) == key => r.clone(),
                _ => {
                    let r = std::sync::Arc::new(crate::entities::drawing::hatch::Regions::new(ctx.doc, ctx.normal, z));
                    *cache = Some((key.0, key.1, r.clone()));
                    r
                }
            }
        };
        regions.boundary(p)
    }
}

impl Command for HatchCmd {
    fn name(&self) -> &'static str {
        "해치"
    }
    fn preview_look(&self) -> PreviewLook {
        PreviewLook::Fills
    }
    fn prompt(&self) -> String {
        let (p, s, a) = {
            let h = HATCH.lock().unwrap();
            (h.pattern.clone(), h.scale, h.angle)
        };
        match self.option {
            1 => {
                let names: Vec<&str> = crate::entities::drawing::hatch::pattern_names().map(|(n, _)| n).collect();
                format!("패턴 이름 [{}]", names.join(", "))
            }
            2 => format!("축척 <{}>", s.map(crate::entities::drawing::dim::format_value).unwrap_or("자동".into())),
            3 => format!("각도 <{}>", crate::entities::drawing::dim::format_value(a.to_degrees())),
            _ => format!("내부 점 클릭 또는 [패턴(P)/축척(S)/각도(A)] <{}>", if p.is_empty() { "ANSI31" } else { &p }),
        }
    }
    fn wants_number(&self) -> bool {
        matches!(self.option, 2 | 3)
    }
    fn input(&mut self, inp: Input, ctx: &Ctx) -> Step {
        match (self.option, inp) {
            (1, Input::Text(t)) => {
                if crate::entities::drawing::hatch::pattern(&t).is_none() {
                    return Step::Message(format!("알 수 없는 패턴: {t}"));
                }
                HATCH.lock().unwrap().pattern = t;
                self.option = 0;
                Step::Continue
            }
            (2, Input::Number(v)) if v > 0.0 => {
                HATCH.lock().unwrap().scale = Some(v);
                self.option = 0;
                Step::Continue
            }
            (3, Input::Number(v)) => {
                HATCH.lock().unwrap().angle = v.to_radians();
                self.option = 0;
                Step::Continue
            }
            (1..=3, Input::Enter) => {
                self.option = 0;
                Step::Continue
            }
            (0, Input::Text(t)) => {
                self.option = match t.as_str() {
                    "P" | "패턴" => 1,
                    "S" | "축척" => 2,
                    "A" | "각도" => 3,
                    _ => return Step::Message("P, S, A 중에서 고르세요.".into()),
                };
                Step::Continue
            }
            (0, Input::Point(p)) => match self.boundary(p, ctx) {
                Some(loops) => {
                    let (name, scale, angle) = hatch_settings(ctx.doc);
                    let h = crate::entities::drawing::hatch::new_hatch(loops, ctx.normal, &name, scale, angle);
                    Step::Commit(vec![Op::Add(ctx.new_entity(Geom::Hatch(Box::new(h))))], true)
                }
                None => Step::Message("클릭한 점을 둘러싼 닫힌 경계가 없습니다. 선이 서로 만나는지 확인하세요.".into()),
            },
            (0, Input::Enter) => Step::Done,
            _ => Step::Continue,
        }
    }
    fn preview(&self, cursor: DVec3, ctx: &Ctx) -> Vec<Geom> {
        if self.option != 0 {
            return Vec::new();
        }
        // The hatch a click here would make, with its boundary.
        match self.boundary(cursor, ctx) {
            Some(loops) => {
                let (name, scale, angle) = hatch_settings(ctx.doc);
                let mut out: Vec<Geom> = loops.iter().map(|l| poly(l, ctx.normal, true)).collect();
                let h = crate::entities::drawing::hatch::new_hatch(loops, ctx.normal, &name, scale, angle);
                if !h.solid {
                    out.push(Geom::Hatch(Box::new(h)));
                }
                out
            }
            None => Vec::new(),
        }
    }
}
