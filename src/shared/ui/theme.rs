//! Look and feel: fonts and colours.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Visuals};
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(77, 158, 255);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(38, 79, 128);
pub const PANEL: Color32 = Color32::from_rgb(32, 35, 40);
pub const PANEL_DARK: Color32 = Color32::from_rgb(25, 28, 32);
pub const BORDER: Color32 = Color32::from_rgb(48, 52, 59);
pub const TEXT: Color32 = Color32::from_rgb(214, 218, 224);
pub const TEXT_DIM: Color32 = Color32::from_rgb(140, 147, 158);
pub const SNAP: Color32 = Color32::from_rgb(255, 196, 0);
pub const ERROR: Color32 = Color32::from_rgb(255, 120, 110);

/// The family for titles: 뚝딱체 Bold, the 뚝딱 series' own typeface.
pub fn title_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(TITLE.into()))
}

const TITLE: &str = "ttukttak";

/// Use Malgun Gothic (Windows' Korean UI font) when it is installed, so
/// Hangul and Latin share one typeface. Titles use 뚝딱체 (built into the
/// program: the 2,350 common Hangul syllables, Latin and punctuation;
/// anything else falls back to the UI font).
fn load_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let candidates = [
        ("malgun", r"C:\Windows\Fonts\malgun.ttf"),
        ("applesd", "/System/Library/Fonts/AppleSDGothicNeo.ttc"),
        ("noto-cjk", "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc"),
    ];
    for (name, path) in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            fonts.families.entry(FontFamily::Proportional).or_default().insert(0, name.into());
            // Monospace keeps its Latin font; Hangul falls back to this one.
            fonts.families.entry(FontFamily::Monospace).or_default().push(name.into());
            break;
        }
    }
    fonts.font_data.insert(
        TITLE.into(),
        Arc::new(FontData::from_static(include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/brand/fonts/Ttukttak-Bold-ui.ttf")))),
    );
    let mut title = vec![TITLE.to_string()];
    title.extend(fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(FontFamily::Name(TITLE.into()), title);
    ctx.set_fonts(fonts);
}

pub fn apply(ctx: &egui::Context) {
    load_fonts(ctx);
    let mut v = Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = Color32::from_rgb(38, 42, 48);
    v.extreme_bg_color = PANEL_DARK;
    v.faint_bg_color = Color32::from_rgb(36, 40, 45);
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.selection.bg_fill = ACCENT_DIM;
    v.selection.stroke = Stroke::new(1.0, ACCENT);
    v.hyperlink_color = ACCENT;
    v.override_text_color = None;
    let r = CornerRadius::same(4);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.inactive.bg_fill = Color32::from_rgb(44, 48, 55);
    v.widgets.inactive.weak_bg_fill = Color32::from_rgb(44, 48, 55);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(56, 61, 70);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(56, 61, 70);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(72, 78, 88));
    v.widgets.active.bg_fill = ACCENT_DIM;
    v.widgets.active.weak_bg_fill = ACCENT_DIM;
    steady_widgets(&mut v);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v);

    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.5)),
            (TextStyle::Heading, title_font(16.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.spacing.menu_margin = egui::Margin::same(6);
    });
}

/// Every widget state gets a 1px border (clear where none shows) and no
/// grow-on-hover. egui keeps a button's size steady across hover only when
/// the states agree on these; a button given its own `.stroke(...)` would
/// otherwise shrink on hover and push everything beside it (as in 뚝딱문서).
fn steady_widgets(v: &mut Visuals) {
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.expansion = 0.0;
        if w.bg_stroke.width != 1.0 {
            w.bg_stroke = Stroke::new(1.0, if w.bg_stroke.width > 0.0 { w.bg_stroke.color } else { Color32::TRANSPARENT });
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, Color32, Stroke};

    /// Every kind of egui widget the program uses, laid out with the
    /// program's own look; the place and size of each.
    fn layout(pointer: Option<egui::Pos2>) -> Vec<egui::Rect> {
        let ctx = egui::Context::default();
        super::apply(&ctx);
        let mut out = Vec::new();
        let (mut on, mut off, mut n, mut f, mut text, mut col) = (true, false, 1, 0.5f32, String::from("글자"), Color32::RED);
        for frame in 0..4 {
            let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 600.0))), ..Default::default() };
            if let Some(p) = pointer.filter(|_| frame > 0) {
                input.events.push(egui::Event::PointerMoved(p));
            }
            out.clear();
            let mut o = ctx.run_ui(input, |ui| {
                ui.horizontal_wrapped(|ui| {
                    out.push(ui.button("버튼").rect);
                    out.push(ui.small_button("작은").rect);
                    out.push(ui.add(egui::Button::new("틀 없음").frame(false)).rect);
                    out.push(ui.add(egui::Button::new("색").fill(Color32::DARK_GREEN).stroke(Stroke::new(1.0, Color32::GREEN))).rect);
                    out.push(ui.add(egui::Button::selectable(true, "고름")).rect);
                    out.push(ui.selectable_label(false, "안 고름").rect);
                    out.push(ui.checkbox(&mut on, "체크").rect);
                    out.push(ui.radio(off, "라디오").rect);
                    out.push(ui.toggle_value(&mut off, "토글").rect);
                    out.push(ui.add(egui::DragValue::new(&mut n)).rect);
                    out.push(ui.add(egui::Slider::new(&mut f, 0.0..=1.0)).rect);
                    out.push(egui::ComboBox::from_id_salt("c").selected_text("목록").show_ui(ui, |_| {}).response.rect);
                    out.push(ui.menu_button("메뉴", |_| {}).response.rect);
                    out.push(ui.color_edit_button_srgba(&mut col).rect);
                    out.push(ui.add(egui::TextEdit::singleline(&mut text).desired_width(80.0)).rect);
                    out.push(ui.hyperlink_to("링크", "https://example.com").rect);
                });
                out.push(egui::CollapsingHeader::new("접기").show(ui, |ui| ui.label("안")).header_response.rect);
            });
            o.textures_delta.clear();
        }
        out
    }

    #[test]
    fn nothing_moves_or_resizes_under_the_pointer() {
        let still = layout(None);
        for (i, r) in still.iter().enumerate() {
            let hovered = layout(Some(r.center()));
            assert_eq!(still, hovered, "widget {i} changed size (or moved others) when pointed at");
        }
    }
}
