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
        Arc::new(FontData::from_static(include_bytes!("../../assets/brand/fonts/Ttukttak-Bold-ui.ttf"))),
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
