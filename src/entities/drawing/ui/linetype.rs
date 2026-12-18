//! Picking a line type, with a sample of each.

use crate::shared::ui::theme;
use eframe::egui::{self, Color32, Sense, Stroke, pos2, vec2};

/// Display name of a linetype choice.
pub fn linetype_label(name: &str) -> String {
    if name.is_empty() || name.eq_ignore_ascii_case("BYLAYER") {
        "도면층별 (ByLayer)".into()
    } else if name.eq_ignore_ascii_case("BYBLOCK") {
        "블록별 (ByBlock)".into()
    } else if crate::entities::drawing::linetype::is_continuous(name) {
        "실선 (Continuous)".into()
    } else {
        name.to_string()
    }
}

/// Draws a short sample of a dash pattern (solid for `None`).
pub fn linetype_sample(ui: &egui::Ui, r: egui::Rect, dashes: Option<&[f64]>, color: Color32) {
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
pub fn linetype_list(ui: &mut egui::Ui, doc: &crate::entities::drawing::model::Document, current: Option<&str>, with_by: bool) -> Option<String> {
    let mut items: Vec<(String, String, Option<Vec<f64>>)> = Vec::new();
    if with_by {
        items.push((String::new(), linetype_label(""), None));
        items.push(("BYBLOCK".into(), linetype_label("BYBLOCK"), None));
    }
    items.push(("Continuous".into(), linetype_label("Continuous"), None));
    for lt in &doc.linetypes {
        items.push((lt.name.clone(), lt.name.clone(), Some(lt.dashes.clone())));
    }
    for lt in crate::entities::drawing::linetype::standard() {
        if doc.linetype(&lt.name).is_none() {
            items.push((lt.name.clone(), lt.name.clone(), Some(lt.dashes.clone())));
        }
    }
    let mut picked = None;
    for (name, label, dashes) in items {
        let desc = doc.linetype(&name).map(|l| l.desc.clone()).or_else(|| crate::entities::drawing::linetype::standard().into_iter().find(|l| l.name.eq_ignore_ascii_case(&name)).map(|l| l.desc)).unwrap_or_default();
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
pub fn linetype_button(ui: &mut egui::Ui, doc: &crate::entities::drawing::model::Document, current: &str) -> Option<String> {
    let (r, resp) = ui.allocate_exact_size(vec2(26.0, 14.0), Sense::click());
    let col = if resp.hovered() { theme::TEXT } else { theme::TEXT_DIM };
    linetype_sample(ui, r.shrink2(vec2(1.0, 0.0)), doc.linetype(current).map(|l| l.dashes.as_slice()), col);
    let name = if crate::entities::drawing::linetype::is_continuous(current) { "Continuous" } else { current };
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
