use std::sync::Arc;

use egui::{Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals};

pub const BRASS: Color32 = Color32::from_rgb(200, 155, 75);
pub const BRASS_DIM: Color32 = Color32::from_rgb(138, 108, 56);
pub const CRIMSON: Color32 = Color32::from_rgb(209, 78, 70);
pub const CRIMSON_BG: Color32 = Color32::from_rgba_premultiplied(88, 22, 20, 215);
pub const STEEL_BLUE: Color32 = Color32::from_rgb(92, 146, 196);
pub const SAGE_GREEN: Color32 = Color32::from_rgb(94, 174, 120);
pub const AMBER_WARN: Color32 = Color32::from_rgb(218, 158, 62);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 231, 221);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(162, 155, 144);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(112, 107, 99);
pub const HAIRLINE: Color32 = Color32::from_rgb(54, 50, 44);

#[inline]
pub fn bg_base(alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(16, 15, 14, alpha)
}

#[inline]
pub fn bg_card(alpha: u8) -> Color32 {
    let a = alpha.saturating_add(10);
    Color32::from_rgba_unmultiplied(26, 24, 22, a)
}

#[inline]
pub fn bg_recessed(alpha: u8) -> Color32 {
    let a = alpha.saturating_add(16);
    Color32::from_rgba_unmultiplied(12, 11, 10, a)
}

pub fn install_fonts_and_style(ctx: &Context) {
    let mut fonts = FontDefinitions::default();

    // Load crisp Windows Chinese + monospace fonts cleanly
    let cjk_candidates = [
        r"C:\Windows\Fonts\Deng.ttf",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\msyh.ttc",
    ];
    for path in cjk_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("cjk_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Proportional) {
                fam.insert(0, "cjk_ui".to_owned());
            }
            if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
                fam.push("cjk_ui".to_owned());
            }
            break;
        }
    }

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts.font_data.insert(
            "win_mono".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        if let Some(fam) = fonts.families.get_mut(&FontFamily::Monospace) {
            fam.insert(0, "win_mono".to_owned());
        }
    }

    ctx.set_fonts(fonts);

    let mut visuals = Visuals::dark();
    visuals.window_fill = Color32::TRANSPARENT;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(200, 155, 75, 55);
    visuals.selection.stroke = Stroke::new(1.0_f32, BRASS);

    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(24, 22, 20);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(32, 30, 27);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(32, 30, 27);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, HAIRLINE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(44, 40, 35);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 40, 35);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BRASS_DIM);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);

    visuals.widgets.active.bg_fill = Color32::from_rgb(56, 48, 36);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(56, 48, 36);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, BRASS);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);

    ctx.set_visuals(visuals);
}
