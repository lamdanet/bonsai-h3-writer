//! Modern dark theme: a near-black window, slightly lighter cards with soft borders, rounded
//! widgets, the Inter font with Phosphor icons, blue for selected widgets and a configurable accent
//! (violet by default) for the active workspace and the main action.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};

/// Colours of the theme (cool neutral greys).
pub struct Palette;

impl Palette {
    /// Window background (behind the areas).
    pub const GAP: Color32 = Color32::from_rgb(12, 13, 16);
    /// Sidebar, top bar and status bar.
    pub const BAR: Color32 = Color32::from_rgb(16, 18, 22);
    /// Editor headers (area header strips).
    pub const HEADER: Color32 = Color32::from_rgb(21, 23, 28);
    /// Main editor region.
    pub const REGION: Color32 = Color32::from_rgb(19, 21, 26);
    /// Side regions (tool panels).
    pub const SIDE: Color32 = Color32::from_rgb(16, 18, 22);
    /// Card header (hovered).
    pub const PANEL_HEADER: Color32 = Color32::from_rgb(31, 34, 41);
    /// Cards.
    pub const PANEL_BODY: Color32 = Color32::from_rgb(25, 28, 34);
    /// Buttons, dropdowns.
    pub const WIDGET: Color32 = Color32::from_rgb(36, 40, 49);
    pub const WIDGET_HOVER: Color32 = Color32::from_rgb(46, 51, 62);
    /// Text fields, code views.
    pub const INPUT: Color32 = Color32::from_rgb(12, 14, 18);
    /// Selected / active widgets.
    pub const BLUE: Color32 = Color32::from_rgb(59, 110, 230);
    pub const BLUE_HOVER: Color32 = Color32::from_rgb(82, 130, 245);
    /// The default accent ([`bh3::config::DEFAULT_ACCENT`]); the configured accent overrides it at
    /// runtime (see [`accent`]).
    pub const ORANGE: Color32 = Color32::from_rgb(139, 92, 246);
    pub const TEXT: Color32 = Color32::from_rgb(232, 234, 239);
    pub const TEXT_DIM: Color32 = Color32::from_rgb(150, 157, 170);
    pub const TEXT_FAINT: Color32 = Color32::from_rgb(98, 105, 118);
    /// Borders of cards, fields and areas.
    pub const OUTLINE: Color32 = Color32::from_rgb(36, 40, 48);
    pub const OK: Color32 = Color32::from_rgb(74, 201, 120);
    pub const WARN: Color32 = Color32::from_rgb(242, 178, 64);
    pub const ERR: Color32 = Color32::from_rgb(240, 86, 86);
    pub const INFO: Color32 = Color32::from_rgb(96, 165, 250);
    /// Modal dialogs (setup, About, confirmations).
    pub const DIALOG: Color32 = Color32::from_rgb(24, 27, 33);
    /// Hover fill of flat items on the bars (menu titles, sidebar, status segments).
    pub const BAR_HOVER: Color32 = Color32::from_rgb(29, 32, 39);
}

/// Accent presets offered in Settings: (name, colour).
pub const ACCENT_PRESETS: [(&str, [u8; 3]); 5] = [
    ("Violet", bh3::config::DEFAULT_ACCENT),
    ("Blue", [59, 130, 246]),
    ("Teal", [20, 184, 166]),
    ("Orange", [249, 115, 22]),
    ("Pink", [236, 72, 153]),
];

/// Font family of titles (Inter SemiBold).
pub const SEMIBOLD: &str = "semibold";
/// Font family of filled icons (Phosphor Fill; same code points as the regular icons).
pub const ICONS_FILL: &str = "icons-fill";

/// The configured accent colour (stored in egui memory by [`apply`]).
pub fn accent(ctx: &egui::Context) -> Color32 {
    ctx.data(|d| d.get_temp::<Color32>(egui::Id::new("bh3-accent"))).unwrap_or(Palette::ORANGE)
}

/// Monospace font of `size` points.
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// Title font (Inter SemiBold) of `size` points.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Filled icon font of `size` points.
pub fn icon_fill(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(ICONS_FILL.into()))
}

/// The bundled fonts: Inter 4.1 (SIL Open Font License, `assets/fonts/Inter-OFL.txt`), without its
/// private-use characters (U+E000-F8FF): egui takes a glyph from the first font that has it, and
/// Inter's would hide the Phosphor icons at the same code points.
const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");

/// Inter for the interface with the Phosphor icons after it, Inter SemiBold for titles, Cascadia
/// Mono / Consolas (Windows) for prompts. egui's own fonts stay as fallbacks (emoji, symbols).
/// Call once at start-up.
pub fn install_fonts(ctx: &egui::Context) {
    ctx.set_fonts(font_definitions());
}

fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let fallbacks = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.font_data.insert("inter".to_owned(), std::sync::Arc::new(FontData::from_static(INTER_REGULAR)));
    fonts.font_data.insert("inter-semibold".to_owned(), std::sync::Arc::new(FontData::from_static(INTER_SEMIBOLD)));
    fonts.font_data.insert("phosphor".to_owned(), std::sync::Arc::new(egui_phosphor::Variant::Regular.font_data()));
    fonts.font_data.insert("phosphor-fill".to_owned(), std::sync::Arc::new(egui_phosphor::Variant::Fill.font_data()));
    let family = |first: &str, icons: &str| {
        let mut list = vec![first.to_owned(), icons.to_owned()];
        list.extend(fallbacks.iter().cloned());
        list
    };
    fonts.families.insert(FontFamily::Proportional, family("inter", "phosphor"));
    fonts.families.insert(FontFamily::Name(SEMIBOLD.into()), family("inter-semibold", "phosphor"));
    fonts.families.insert(FontFamily::Name(ICONS_FILL.into()), family("phosphor-fill", "inter"));
    for path in [r"C:\Windows\Fonts\CascadiaMono.ttf", r"C:\Windows\Fonts\consola.ttf"] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts.font_data.insert("mono".to_owned(), std::sync::Arc::new(FontData::from_owned(bytes)));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
                family.insert(0, "mono".to_owned());
            }
            break;
        }
    }
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        family.push("phosphor".to_owned());
    }
    fonts
}

/// Apply the theme. Cheap enough to call when settings change (not needed every frame).
///
/// egui follows the Windows light/dark setting by default and keeps one style per theme, so the
/// theme is pinned to dark and both slots get the app's style: Windows Light mode or High Contrast
/// never swaps in egui's light style under the dark palette.
pub fn apply(ctx: &egui::Context, accent_rgb: [u8; 3], scale: f32) {
    let accent = Color32::from_rgb(accent_rgb[0], accent_rgb[1], accent_rgb[2]);
    ctx.data_mut(|d| d.insert_temp(egui::Id::new("bh3-accent"), accent));
    ctx.set_zoom_factor(scale.clamp(0.6, 2.5));
    ctx.set_theme(egui::Theme::Dark);

    let mut style = (*ctx.style_of(egui::Theme::Dark)).clone();
    style.text_styles = [
        (TextStyle::Small, FontId::new(11.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Heading, semibold(18.0)),
        (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
    ]
    .into();
    style.spacing.item_spacing = egui::vec2(7.0, 5.0);
    style.spacing.button_padding = egui::vec2(10.0, 4.0);
    style.spacing.interact_size = egui::vec2(36.0, 24.0);
    style.spacing.combo_height = 320.0;
    style.spacing.scroll = egui::style::ScrollStyle::thin();
    style.spacing.slider_width = 160.0;
    style.spacing.menu_width = 260.0;
    style.spacing.menu_margin = egui::Margin::same(6);

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = Palette::REGION;
    v.window_fill = Palette::DIALOG;
    v.window_stroke = Stroke::new(1.0_f32, Palette::OUTLINE);
    v.window_corner_radius = CornerRadius::same(12);
    v.window_shadow = egui::Shadow { offset: [0, 10], blur: 30, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(120) };
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = Palette::INPUT;
    v.faint_bg_color = Color32::from_rgb(23, 26, 31);
    v.code_bg_color = Palette::INPUT;
    v.hyperlink_color = Color32::from_rgb(120, 170, 255);
    v.selection.bg_fill = Palette::BLUE.gamma_multiply(0.75);
    // The focused text field gets an accent outline.
    v.selection.stroke = Stroke::new(1.0_f32, accent);
    v.text_cursor.stroke = Stroke::new(2.0_f32, accent);
    v.warn_fg_color = Palette::WARN;
    v.error_fg_color = Palette::ERR;
    v.striped = true;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.handle_shape = egui::style::HandleShape::Circle;

    let radius = CornerRadius::same(7);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = Palette::REGION;
    w.noninteractive.weak_bg_fill = Palette::REGION;
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, Palette::OUTLINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT);
    w.noninteractive.corner_radius = radius;

    w.inactive.bg_fill = Palette::WIDGET;
    w.inactive.weak_bg_fill = Palette::WIDGET;
    w.inactive.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(44, 49, 59));
    w.inactive.fg_stroke = Stroke::new(1.0_f32, Palette::TEXT);
    w.inactive.corner_radius = radius;

    w.hovered.bg_fill = Palette::WIDGET_HOVER;
    w.hovered.weak_bg_fill = Palette::WIDGET_HOVER;
    w.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(64, 71, 85));
    w.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;

    w.active.bg_fill = Palette::BLUE;
    w.active.weak_bg_fill = Palette::BLUE;
    w.active.bg_stroke = Stroke::new(1.0_f32, Palette::BLUE_HOVER);
    w.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;

    w.open.bg_fill = Palette::WIDGET_HOVER;
    w.open.weak_bg_fill = Palette::WIDGET_HOVER;
    w.open.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(64, 71, 85));
    w.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    w.open.corner_radius = radius;

    let style = std::sync::Arc::new(style);
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_style_whatever_the_system_theme() {
        let ctx = egui::Context::default();
        // As at start-up: the fonts first (the heading style uses the title font).
        install_fonts(&ctx);
        apply(&ctx, bh3::config::DEFAULT_ACCENT, 1.0);
        // eframe reports the Windows setting in every pass (Light also for High Contrast).
        for system in [egui::Theme::Light, egui::Theme::Dark, egui::Theme::Light] {
            let input = egui::RawInput { system_theme: Some(system), ..Default::default() };
            let _ = ctx.run(input, |_| {});
            let style = ctx.style();
            assert_eq!(ctx.theme(), egui::Theme::Dark);
            assert!(style.visuals.dark_mode);
            assert_eq!(style.visuals.panel_fill, Palette::REGION);
            assert_eq!(style.text_styles[&TextStyle::Body].size, 13.0);
        }
        assert_eq!(ctx.style_of(egui::Theme::Light).visuals.panel_fill, Palette::REGION);
    }

    #[test]
    fn titles_and_filled_icons_have_their_fonts() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let icon = egui_phosphor::regular::PENCIL_SIMPLE;
        for font in [semibold(14.0), icon_fill(18.0), FontId::proportional(13.0), mono(13.0)] {
            assert!(ctx.fonts(|f| f.has_glyphs(&font, "Ag") && f.has_glyphs(&font, icon)), "{font:?}");
        }
    }
}
