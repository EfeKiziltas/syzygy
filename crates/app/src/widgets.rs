//! Small pieces of the window that more than one part of it draws.

use eframe::egui::{
    self, Color32, CornerRadius, Painter, Pos2, Rect, Response, Sense, StrokeKind, Theme,
};

use crate::theme::{self, Paint};

/// How round a slider and its number are. egui lets the filled part of a slider run
/// on past the handle by this much, so it must not be more than the handle hides.
const SLIDER_RADIUS: u8 = 11;

/// A small dot in the colour of an instrument, in front of its controls.
pub fn instrument_dot(ui: &mut egui::Ui, theme: Theme, paint: impl Into<Paint>) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, theme::CONTROL_HEIGHT), Sense::hover());
    paint_dot(
        ui.painter(),
        rect.center(),
        theme::instrument_accent(paint, theme),
    );
}

/// Paints the dot of an instrument: a disc with a soft edge around it.
pub fn paint_dot(painter: &Painter, centre: Pos2, colour: Color32) {
    painter.circle_filled(centre, 8.0, colour.gamma_multiply(0.25));
    painter.circle_filled(centre, 4.5, colour);
}

/// Makes the sliders in `ui` look right on a card: a handle hides the rail
/// behind it, and the filled part is in `accent`, or in the theme's colour.
pub fn style_sliders(ui: &mut egui::Ui, theme: Theme, accent: Option<Color32>) {
    let [rest, hovered, pressed] = theme::slider_fills(theme);
    let visuals = ui.visuals_mut();
    visuals.widgets.inactive.bg_fill = rest;
    visuals.widgets.hovered.bg_fill = hovered;
    visuals.widgets.active.bg_fill = pressed;
    for state in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        state.corner_radius = CornerRadius::same(SLIDER_RADIUS);
    }
    if let Some(accent) = accent {
        visuals.selection.bg_fill = accent;
    }
}

/// Rings `rect` while the keyboard is on what is drawn in it, so it can be seen.
pub fn paint_focus(ui: &egui::Ui, response: &Response, rect: Rect) {
    if response.has_focus() {
        let stroke = ui.visuals().selection.stroke;
        ui.painter()
            .rect_stroke(rect.shrink(1.0), 4.0, stroke, StrokeKind::Inside);
    }
}
