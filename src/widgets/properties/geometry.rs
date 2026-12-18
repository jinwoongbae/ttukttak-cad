//! The selected object's own values, by kind: points, sizes, angles, text,
//! dimension and hatch settings, block attributes …

use crate::entities::drawing::model::Geom;
use crate::entities::drawing::geom;
use crate::entities::session::Session;
use crate::entities::session::command::Op;
use crate::shared::ui::theme;
use eframe::egui::{self};
use glam::{DVec2, DVec3};
use crate::shared::lib::format::*;

pub(super) fn props(ui: &mut egui::Ui, s: &mut Session, view_height: f64, i: usize) {
    let mut g = s.doc.entities[i].geom.clone();
    let speed = (view_height / 400.0).max(1e-6);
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
            let dynamic = if ins.block.vis.is_some() { Some((ins.block.clone(), Some(ins.state))) } else { ins.block.source.clone().map(|s| { let cur = crate::entities::drawing::block::guess_state(&s, &ins.block); (s, cur) }) };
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
                        crate::entities::drawing::block::switch_block(ins, src.clone());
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
            use crate::entities::drawing::tolerance::{SYMBOLS, first_row, set_first_row};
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
            if s.kind == crate::entities::drawing::model::SolidKind::Region {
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
                for (name, desc) in crate::entities::drawing::hatch::pattern_names() {
                    if ui.selectable_label(h.pattern == name, format!("{name}  {desc}")).clicked() {
                        pick = Some(name);
                    }
                }
            });
            if let Some(name) = pick {
                let nh = crate::entities::drawing::hatch::new_hatch(h.loops.clone(), h.normal, name, h.scale, h.angle);
                **h = crate::entities::drawing::model::Hatch { origin: h.origin, ..nh };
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
            ro(ui, "면적", fmt(crate::entities::drawing::hatch::hatch_area(h)));
        }
        Geom::Dim(d) => {
            ro(ui, "측정값", crate::entities::drawing::dim::format_value(crate::entities::drawing::dim::measurement(d)));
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
                    (crate::entities::drawing::model::ATT_INVISIBLE, "숨김", "삽입한 블록에서 값을 표시하지 않음"),
                    (crate::entities::drawing::model::ATT_CONSTANT, "고정", "값을 묻지 않고 기본값을 그대로 표시"),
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
            let mut chosen: Option<crate::entities::drawing::model::TextStyle> = None;
            egui::ComboBox::from_id_salt(("text_style", i)).selected_text(&t.style).width(150.0).show_ui(ui, |ui| {
                for st in &s.doc.styles {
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
            let found = |f: &str| f.is_empty() || crate::entities::drawing::text::font_available(f);
            if !found(&t.font) || !found(&t.bigfont) {
                ui.label("");
                ui.label(egui::RichText::new("글꼴 파일이 없어 맑은 고딕으로 표시").color(theme::TEXT_DIM).size(11.5))
                    .on_hover_text(format!("{} {}\n도면 폴더나 %APPDATA%\\ttukttak-cad\\fonts 에 넣으면 사용합니다.", t.font, t.bigfont));
                ui.end_row();
            }
        }
    });
    if let Some(f) = changed {
        s.apply_coalesced(vec![Op::Set(i, g)], (i as u64) << 8 | f);
    }
}
