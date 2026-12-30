use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use egui::{Color32, CornerRadius, Stroke};

/// Panel and window background: a cool near-black that sits with the starfield
/// rather than egui's neutral grey.
const PANEL_FILL: Color32 = Color32::from_rgb(14, 17, 24);
/// Text-field and scroll-track background, one step darker than the panel.
const FIELD_FILL: Color32 = Color32::from_rgb(8, 10, 15);
/// Section cards, one step lighter than the panel they sit on.
pub(super) const CARD_FILL: Color32 = Color32::from_rgb(24, 29, 40);
/// Button / inactive widget fills, lightening through hover and press.
const WIDGET_FILL: Color32 = Color32::from_rgb(42, 50, 68);
const WIDGET_HOVER_FILL: Color32 = Color32::from_rgb(54, 64, 86);
const WIDGET_ACTIVE_FILL: Color32 = Color32::from_rgb(66, 78, 104);
/// Outline of a switched-off toggle. WCAG 1.4.11 wants 3:1 for control
/// boundaries; this is ~4:1 on `CARD_FILL`.
pub(super) const WIDGET_BORDER: Color32 = Color32::from_rgb(112, 125, 150);
/// Accent for selection, focus, links and the primary button.
pub(super) const ACCENT: Color32 = Color32::from_rgb(140, 190, 255);
/// Text and marks drawn on top of `ACCENT` (~10:1).
pub(super) const ON_ACCENT: Color32 = PANEL_FILL;
const ACCENT_FILL: Color32 = Color32::from_rgb(36, 62, 104);

/// Applies the app's egui theme and icon font once, on the first UI pass.
///
/// Runs in `EguiPrimaryContextPass` rather than `Startup` because the egui
/// context only exists once bevy_egui has set up the primary window.
pub(super) fn apply_theme(mut contexts: EguiContexts, mut applied: Local<bool>) -> Result {
    if *applied {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;

    let mut fonts = egui::FontDefinitions::default();
    // Embedded, not loaded from the assets folder, so the panel never depends on
    // it. A variable font: `ui.rs:semibold` picks the heavier weight from it.
    // Trimmed (see ASSET_ATTRIBUTION.md): the full Inter has glyphs at the
    // private-use codepoints of the Phosphor icons and would replace them.
    fonts.font_data.insert(
        "inter".to_owned(),
        egui::FontData::from_static(include_bytes!("../../assets/fonts/InterVariable.ttf")).into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    // The solid variant: the thin Regular glyphs vanish at body text size.
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Fill);
    ctx.set_fonts(fonts);

    // A space viewer is dark-only: following a light OS theme would put the
    // panel on a white background beside a black viewport, and the contrast
    // tuning below assumes dark.
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.style_mut_of(egui::Theme::Dark, style_dark);

    *applied = true;
    Ok(())
}

fn style_dark(style: &mut egui::Style) {
    for (style_key, font_id) in style.text_styles.iter_mut() {
        font_id.size = match style_key {
            egui::TextStyle::Small => 12.0,
            egui::TextStyle::Body => 14.0,
            egui::TextStyle::Monospace => 13.0,
            egui::TextStyle::Button => 14.0,
            egui::TextStyle::Heading => 20.0,
            _ => font_id.size,
        };
    }

    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 28.0;

    let visuals = &mut style.visuals;
    visuals.panel_fill = PANEL_FILL;
    visuals.window_fill = PANEL_FILL;
    visuals.extreme_bg_color = FIELD_FILL;
    visuals.faint_bg_color = WIDGET_FILL;
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.menu_corner_radius = CornerRadius::same(8);
    visuals.hyperlink_color = ACCENT;
    visuals.selection.bg_fill = ACCENT_FILL;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);

    let widgets = &mut visuals.widgets;
    for (state, fill) in [
        (&mut widgets.inactive, WIDGET_FILL),
        (&mut widgets.hovered, WIDGET_HOVER_FILL),
        (&mut widgets.active, WIDGET_ACTIVE_FILL),
        (&mut widgets.open, WIDGET_HOVER_FILL),
    ] {
        state.corner_radius = CornerRadius::same(6);
        state.bg_stroke = Stroke::NONE;
        state.fg_stroke.color = Color32::from_gray(225);
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
    }
    // Keyboard focus is drawn with the hovered style, so it keeps an outline.
    widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    widgets.noninteractive.corner_radius = CornerRadius::same(6);
    widgets.noninteractive.bg_fill = PANEL_FILL;
    widgets.noninteractive.weak_bg_fill = PANEL_FILL;
    visuals.slider_trailing_fill = true;

    // Accessibility (WCAG 1.4.3): egui's dark default body text (~gray 140)
    // leaves no headroom for a *passing* weaker colour. On `CARD_FILL` these
    // give ~10:1 for body text and ~6.9:1 for hints and secondary text.
    widgets.noninteractive.fg_stroke.color = Color32::from_gray(205);
    visuals.weak_text_alpha = 0.78;
}
