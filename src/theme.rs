use eframe::egui::{self, Color32, CornerRadius, Stroke};

pub const ACCENT: Color32 = Color32::from_rgb(124, 108, 242);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(52, 47, 92);
pub const BG: Color32 = Color32::from_rgb(24, 25, 31);
pub const PANEL: Color32 = Color32::from_rgb(18, 19, 24);
pub const CARD: Color32 = Color32::from_rgb(34, 35, 43);
pub const CARD_HOVER: Color32 = Color32::from_rgb(42, 43, 53);
pub const TEXT: Color32 = Color32::from_rgb(232, 232, 238);
pub const MUTED: Color32 = Color32::from_rgb(140, 142, 156);
pub const DANGER: Color32 = Color32::from_rgb(235, 87, 87);
pub const MOVE: Color32 = Color32::from_rgb(66, 153, 225);
pub const OK: Color32 = Color32::from_rgb(72, 187, 120);
pub const GOLD: Color32 = Color32::from_rgb(246, 196, 69);

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|style| {
        let v = &mut style.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = PANEL;
        v.window_fill = Color32::from_rgb(30, 31, 38);
        v.extreme_bg_color = Color32::from_rgb(14, 15, 19);
        v.faint_bg_color = Color32::from_rgb(28, 29, 36);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT_SOFT;
        v.selection.stroke = Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        v.window_corner_radius = CornerRadius::same(12);
        v.window_stroke = Stroke::new(1.0, Color32::from_rgb(52, 53, 64));
        let r = CornerRadius::same(7);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open, &mut v.widgets.noninteractive] {
            w.corner_radius = r;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(40, 41, 50));
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(38, 39, 48);
        v.widgets.inactive.bg_fill = Color32::from_rgb(38, 39, 48);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(50, 51, 63);
        v.widgets.hovered.bg_fill = Color32::from_rgb(50, 51, 63);
        v.widgets.active.weak_bg_fill = ACCENT_SOFT;
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.interact_size.y = 26.0;
    });
}
