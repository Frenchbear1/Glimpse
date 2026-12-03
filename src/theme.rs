use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Visuals,
};
use std::sync::Arc;

pub const ACCENT: Color32 = Color32::from_rgb(0x4F, 0x8C, 0xFF);
pub const ACCENT_2: Color32 = Color32::from_rgb(0x8B, 0x5C, 0xF6);
pub const BG: Color32 = Color32::from_rgb(0x15, 0x17, 0x1c);
pub const PANEL: Color32 = Color32::from_rgb(0x1c, 0x1f, 0x26);
pub const CARD: Color32 = Color32::from_rgb(0x23, 0x27, 0x30);
pub const CARD_HOVER: Color32 = Color32::from_rgb(0x2b, 0x30, 0x3b);
pub const CONTROL: Color32 = Color32::from_rgb(0x34, 0x3a, 0x46);
pub const CONTROL_HOVER: Color32 = Color32::from_rgb(0x40, 0x47, 0x55);
pub const CONTROL_EDGE: Color32 = Color32::from_rgb(0x4a, 0x51, 0x60);
pub const TEXT: Color32 = Color32::from_rgb(0xE8, 0xEA, 0xED);
pub const MUTED: Color32 = Color32::from_rgb(0x9A, 0xA0, 0xAB);
pub const BORDER: Color32 = Color32::from_rgb(0x33, 0x38, 0x44);
pub const DANGER: Color32 = Color32::from_rgb(0xF2, 0x6D, 0x6D);
pub const WARN: Color32 = Color32::from_rgb(0xF5, 0xB0, 0x41);
pub const GOOD: Color32 = Color32::from_rgb(0x4A, 0xDE, 0x80);

pub fn apply(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, path) in [
        ("segoe", r"C:\Windows\Fonts\segoeui.ttf"),
        ("segoe-sb", r"C:\Windows\Fonts\seguisb.ttf"),
        ("segoe-symbol", r"C:\Windows\Fonts\seguisym.ttf"),
        ("segoe-emoji", r"C:\Windows\Fonts\seguiemj.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            let fam = fonts.families.entry(FontFamily::Proportional).or_default();
            if name == "segoe" {
                fam.insert(0, name.into());
            } else if name != "segoe-sb" {
                fam.push(name.into());
            }
        }
    }
    if fonts.font_data.contains_key("segoe-sb") {
        fonts.families.insert(
            FontFamily::Name("bold".into()),
            vec!["segoe-sb".into(), "segoe".into()],
        );
    } else {
        let prop = fonts.families[&FontFamily::Proportional].clone();
        fonts.families.insert(FontFamily::Name("bold".into()), prop);
    }
    ctx.set_fonts(fonts);

    let mut v = Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = CARD;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = ACCENT.linear_multiply(0.55);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    let r = CornerRadius::same(8);
    v.widgets.noninteractive.corner_radius = r;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    // bg_fill = slider rails, checkbox boxes, handles; weak_bg_fill = buttons.
    // Both must stand out against cards (CARD) as well as the window (PANEL).
    v.widgets.inactive.corner_radius = r;
    v.widgets.inactive.bg_fill = CONTROL;
    v.widgets.inactive.weak_bg_fill = CONTROL;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, CONTROL_EDGE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.5_f32, TEXT);
    v.widgets.hovered.corner_radius = r;
    v.widgets.hovered.bg_fill = CONTROL_HOVER;
    v.widgets.hovered.weak_bg_fill = CONTROL_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT.linear_multiply(0.7));
    v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, Color32::WHITE);
    v.slider_trailing_fill = true;
    v.widgets.active.corner_radius = r;
    v.widgets.active.bg_fill = ACCENT.linear_multiply(0.6);
    v.widgets.active.weak_bg_fill = ACCENT.linear_multiply(0.6);
    v.widgets.open.corner_radius = r;
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    // Always dark, even when Windows itself is in light mode.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, v.clone());
    ctx.set_visuals_of(egui::Theme::Light, v);

    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.slider_width = 220.0;
        s.spacing.slider_rail_height = 6.0;
        s.spacing.icon_width = 20.0;
        s.spacing.icon_width_inner = 10.0;
        use egui::{FontId, TextStyle};
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles
            .insert(TextStyle::Button, FontId::proportional(14.5));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(
            TextStyle::Heading,
            FontId::new(22.0, FontFamily::Name("bold".into())),
        );
    });
}

pub fn bold(size: f32) -> egui::FontId {
    egui::FontId::new(size, FontFamily::Name("bold".into()))
}

/// A filled accent button.
pub fn primary_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .color(Color32::WHITE)
                .font(bold(14.5)),
        )
        .fill(ACCENT)
        .corner_radius(CornerRadius::same(8)),
    )
}
