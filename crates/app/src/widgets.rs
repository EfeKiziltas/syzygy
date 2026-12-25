//! Small pieces of the window that more than one part of it draws.

use eframe::egui::{
    self, Color32, ComboBox, CornerRadius, InnerResponse, Painter, Pos2, Rect, Response, Sense,
    StrokeKind, Theme,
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

/// Rings `rect`, whose corners have this `radius`, while the keyboard is on what
/// is drawn in it, so it can be seen.
pub fn paint_focus(ui: &egui::Ui, response: &Response, rect: Rect, radius: f32) {
    if response.has_focus() {
        let stroke = ui.visuals().selection.stroke;
        ui.painter()
            .rect_stroke(rect.shrink(1.0), radius, stroke, StrokeKind::Inside);
    }
}

/// Whether what is pressed in this frame is pressed by a key or a screen reader,
/// and not with the mouse. Only then has the keyboard to go somewhere else when
/// that control is gone.
#[must_use]
pub fn by_key(ctx: &egui::Context) -> bool {
    !ctx.input(|input| input.pointer.any_click())
}

/// Whether Space was pressed in this frame. The repeats of a held key do not count.
#[must_use]
pub fn space_was_pressed(input: &egui::InputState) -> bool {
    input.events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Space,
                pressed: true,
                repeat: false,
                ..
            }
        )
    })
}

/// Shows `list`, a drop-down list that screen readers call `name`. `items` draws
/// what is in it and says what was picked.
///
/// egui closes a list when the mouse is clicked, and only then. This one closes
/// whenever something was picked, and a keyboard that was in it is on the list
/// again afterwards, not at the start of the window.
pub fn drop_down<T>(
    ui: &mut egui::Ui,
    list: ComboBox,
    name: &str,
    items: impl FnOnce(&mut egui::Ui) -> Option<T>,
) -> InnerResponse<Option<T>> {
    let shown = list.show_ui(ui, |ui| {
        let picked = items(ui);
        if picked.is_some() {
            ui.close();
        }
        picked
    });
    let by_key = by_key(ui);
    // Kept while the list is open: whether the mouse has not been clicked since.
    let was_open = open_by_key(shown.response.id);
    if shown.inner.is_some() {
        ui.data_mut(|data| {
            let never_clicked = data.get_temp_mut_or(was_open, true);
            *never_clicked &= by_key;
        });
    } else if ui.data_mut(|data| data.remove_temp(was_open)) == Some(true) && by_key {
        shown.response.request_focus();
    }
    InnerResponse::new(shown.inner.flatten(), shown.response.accessible_name(name))
}

/// Where it is kept that a list was opened without the mouse.
fn open_by_key(list: egui::Id) -> egui::Id {
    list.with("open without a click")
}

/// Leaves the keyboard to somebody else after something was picked from the
/// [`drop_down`] list with this `response`.
pub fn leave_list(ui: &egui::Ui, response: &egui::Response) {
    ui.data_mut(|data| data.remove::<bool>(open_by_key(response.id)));
}

/// Shows `problem` in red, if there is one. What is drawn after it is the same
/// control for egui either way: the press that ends the typing of something wrong
/// takes the problem away, and has to reach what was pressed.
pub fn problem_line(ui: &mut egui::Ui, problem: Option<impl Into<egui::RichText>>) {
    match problem {
        Some(problem) => {
            ui.colored_label(ui.visuals().error_fg_color, problem);
        }
        None => ui.skip_ahead_auto_ids(1),
    }
}

/// Scrolls to the control that the keyboard has just come to, if it is cut off
/// or out of sight. For the end of a scroll area. A control that had the keyboard
/// last and has it again is left where it is: Save gives it back like that.
///
/// With `is_scrolling`, something is being scrolled to already and this leaves
/// it at that: egui goes only to the last place it is given.
pub fn scroll_to_focus(ui: &egui::Ui, is_scrolling: bool) {
    let Some(focused) = ui.memory(egui::Memory::focused) else {
        return;
    };
    let seen = egui::Id::NULL.with("focus seen");
    let before = ui.data_mut(|data| {
        let before = data.get_temp::<egui::Id>(seen);
        data.insert_temp(seen, focused);
        before
    });
    // While the mouse is down, what it holds must not move away under it.
    if is_scrolling || Some(focused) == before || ui.input(|input| input.pointer.any_down()) {
        return;
    }
    let control = ui.ctx().read_response(focused);
    // Only what is in a scroll area is ever cut off; a list that is open is in
    // a layer of its own and sees to itself.
    if let Some(control) = control
        && control.layer_id == ui.layer_id()
        && !control.interact_rect.contains_rect(control.rect)
    {
        ui.scroll_to_rect(control.rect, None);
    }
}
