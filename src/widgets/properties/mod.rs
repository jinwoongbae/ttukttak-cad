//! The properties panel on the right.

mod geometry;

use crate::entities::drawing::model::{Color, EntColor};
use crate::entities::session::Session;
use crate::shared::ui::theme;
use eframe::egui::{self};
use crate::entities::drawing::ui::color::*;
use crate::entities::drawing::ui::linetype::*;
use crate::shared::lib::format::*;
use crate::shared::ui::controls::*;

/// What is selected and its properties, or the drawing's when nothing is.
/// `view_height` sets how fast values change when dragged.
pub fn show(ui: &mut egui::Ui, s: &mut Session, view_height: f64) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new("속성").font(theme::title_font(15.0)));
    ui.add_space(2.0);
    ui.separator();
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        if s.sel.is_empty() {
            ui.label(egui::RichText::new("선택된 객체 없음").color(theme::TEXT_DIM));
            ui.add_space(8.0);
            section(ui, "도면");
            egui::Grid::new("doc_props").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("현재 레이어");
                let cur = s.doc.current_layer;
                let mut chosen = cur;
                egui::ComboBox::from_id_salt("cur_layer")
                    .selected_text(s.doc.layers[cur].name.clone())
                    .width(140.0)
                    .show_ui(ui, |ui| {
                        for (i, l) in s.doc.layers.iter().enumerate() {
                            ui.selectable_value(&mut chosen, i, &l.name);
                        }
                    });
                if chosen != cur {
                    s.edit_doc(None, |d| d.current_layer = chosen);
                }
                ui.end_row();
                ui.label("선 종류 축척");
                let mut lts = s.doc.ltscale;
                let r = ui.add(egui::DragValue::new(&mut lts).speed(0.05).range(1e-6..=1e9).max_decimals(4));
                if r.on_hover_text("도면 전체의 점선 간격 배율 (LTSCALE)").changed() && lts > 0.0 {
                    s.edit_doc(Some(0x17_5CA1E), |d| d.ltscale = lts);
                }
                ui.end_row();
                ui.label("테두리");
                ui.horizontal(|ui| {
                    let (mut wf, mut imf) = (s.doc.wipeout_frame, s.doc.image_frame);
                    if ui.checkbox(&mut wf, "가림 영역").on_hover_text("가림 영역의 윤곽선 표시 (WIPEOUT 프레임)").changed() {
                        s.edit_doc(None, |d| d.wipeout_frame = wf);
                    }
                    if ui.checkbox(&mut imf, "이미지").on_hover_text("이미지의 윤곽선 표시 (IMAGEFRAME)").changed() {
                        s.edit_doc(None, |d| d.image_frame = imf);
                    }
                });
                ui.end_row();
                ui.label("객체 수");
                ui.label(s.doc.entities.len().to_string());
                ui.end_row();
                ui.label("레이어 수");
                ui.label(s.doc.layers.len().to_string());
                ui.end_row();
                if let Some((lo, hi)) = s.doc.bounds() {
                    let d = hi - lo;
                    ui.label("크기");
                    ui.label(format!("{} × {} × {}", fmt(d.x), fmt(d.y), fmt(d.z)));
                    ui.end_row();
                }
            });
            return;
        }

        let sel: Vec<usize> = s.sel.iter().copied().collect();
        let mut kinds: Vec<(&str, usize)> = Vec::new();
        for &i in &sel {
            let k = s.doc.entities[i].geom.kind_name();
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
            let first = s.doc.entities[sel[0]].layer;
            let same = sel.iter().all(|i| s.doc.entities[*i].layer == first);
            let mut chosen: Option<usize> = None;
            egui::ComboBox::from_id_salt("sel_layer")
                .selected_text(if same { s.doc.layers[first].name.clone() } else { "*여러 개*".into() })
                .width(140.0)
                .show_ui(ui, |ui| {
                    for (i, l) in s.doc.layers.iter().enumerate() {
                        if ui.selectable_label(same && i == first, &l.name).clicked() {
                            chosen = Some(i);
                        }
                    }
                });
            if let Some(l) = chosen {
                s.edit_doc(None, |d| sel.iter().for_each(|i| d.entities[*i].layer = l));
            }
            ui.end_row();
            // Colour.
            ui.label("색상");
            let c0 = s.doc.entities[sel[0]].color;
            let same_c = sel.iter().all(|i| s.doc.entities[*i].color == c0);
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
                s.edit_doc(None, |d| sel.iter().for_each(|i| d.entities[*i].color = c));
            }
            ui.end_row();
            // Linetype.
            ui.label("선 종류");
            let l0 = s.doc.entities[sel[0]].linetype.clone();
            let same_l = sel.iter().all(|i| s.doc.entities[*i].linetype.eq_ignore_ascii_case(&l0));
            let mut chosen_l: Option<String> = None;
            egui::ComboBox::from_id_salt("sel_ltype")
                .selected_text(if same_l { linetype_label(&l0) } else { "*여러 개*".into() })
                .width(140.0)
                .show_ui(ui, |ui| {
                    chosen_l = linetype_list(ui, &s.doc, if same_l { Some(&l0) } else { None }, true);
                });
            if let Some(lt) = chosen_l {
                s.edit_doc(None, |d| {
                    d.ensure_linetype(&lt);
                    sel.iter().for_each(|i| d.entities[*i].linetype = lt.clone());
                });
            }
            ui.end_row();
            ui.label("선 종류 축척");
            let mut s0 = s.doc.entities[sel[0]].ltscale;
            let r = ui.add(egui::DragValue::new(&mut s0).speed(0.05).range(1e-6..=1e9).max_decimals(4));
            if r.on_hover_text("이 객체의 점선 간격 배율 (도면 전체 배율에 곱해짐)").changed() && s0 > 0.0 {
                s.edit_doc(Some(0x17_5CA1F), |d| sel.iter().for_each(|i| d.entities[*i].ltscale = s0));
            }
            ui.end_row();
        });
        if sel.len() == 1 {
            ui.add_space(8.0);
            section(ui, "형상");
            geometry::props(ui, s, view_height, sel[0]);
        }
    });
}

