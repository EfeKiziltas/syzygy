//! Small pieces of the window that more than one part of it draws.

use std::ops::RangeInclusive;

use eframe::egui::emath::Numeric;
use eframe::egui::{
    self, Align2, Color32, ComboBox, CornerRadius, DragValue, FontId, InnerResponse, Painter, Pos2,
    Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Theme, WidgetInfo,
};

use crate::focus::by_key;
use crate::theme;
use syzygy_document::colours::Paint;

/// How round a slider and its number are. egui lets the filled part of a slider run
/// on past the handle by this much, so it must not be more than the handle hides.
const SLIDER_RADIUS: u8 = 11;

/// How far the mouse goes at least, in points, to drag a number through all of its
/// range, so that it can stop at each when there are few.
const SHORTEST_DRAG: f64 = 160.0;

/// A list entry whose position can come to mean something else while the
/// list is open. A delayed click must still belong to the same choice.
pub fn list_choice<'a>(
    ui: &mut egui::Ui,
    key: impl egui::AsIdSalt,
    selected: bool,
    label: impl egui::IntoAtoms<'a>,
) -> Response {
    ui.push_id(key, |ui| ui.selectable_label(selected, label))
        .inner
}

/// Give a disabled button a separate identity. A screen-reader click
/// addressed to it can arrive after the action becomes available.
pub fn action_button(ui: &mut egui::Ui, label: &str, enabled: bool) -> Response {
    if enabled && ui.is_enabled() {
        ui.button(label)
    } else {
        ui.add_enabled_ui(false, |ui| ui.button(label)).inner
    }
}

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

/// A whole number that can be dragged, typed, or changed with the arrow keys, kept in
/// `range`. A typed one counts when it is complete, so that 140 is not 1 and 14 on the way.
pub fn whole_number<N: Numeric>(
    ui: &mut egui::Ui,
    number: &mut N,
    range: RangeInclusive<N>,
) -> Response {
    // How much one point of dragging changes it, and also one arrow key, for which
    // less than 1 would be rounded away.
    let speed = if ui.input(|input| input.pointer.any_down()) {
        ((range.end().to_f64() - range.start().to_f64()) / SHORTEST_DRAG).min(1.0)
    } else {
        1.0
    };
    ui.add(
        DragValue::new(number)
            .range(range)
            .speed(speed)
            .update_while_editing(false),
    )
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

/// The big Play/Stop pill with its glyph. Use a scope of its own so it can
/// be disabled while closing. Returns whether it was clicked.
///
/// The glyph is drawn as a shape, not text, so it never depends on a font.
pub fn play_button(ui: &mut egui::Ui, theme: Theme, command: crate::transport::Command) -> bool {
    let playing = command == crate::transport::Command::Stop;
    let output = crate::focus::output_controls(ui.ctx());
    if !playing && output.closing {
        ui.disable();
    }
    let label = if playing { "Stop" } else { "Play" };
    // A press on Stop belongs to Stop, even if a replacement device is
    // ready to play before the press reaches this frame.
    let (button, rect) = ui.allocate_space(theme::PLAY_SIZE);
    let button = button.with((output.revision, ui.is_enabled()));
    let response = ui.interact(rect, button.with(playing), Sense::click());
    if playing {
        crate::focus::hold_play_on_press(&response);
    }
    if ui.memory(|memory| memory.has_focus(button.with(!playing))) {
        response.request_focus();
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    let fill = theme::play_fill(theme, playing, response.hovered());
    let glow = egui::epaint::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: fill.gamma_multiply(0.45),
    };
    painter.add(glow.as_shape(rect, radius));
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, egui::Color32::from_white_alpha(70)),
        StrokeKind::Inside,
    );
    let ink = egui::Color32::WHITE;
    let glyph_centre = Pos2::new(rect.left() + 28.0, rect.center().y);
    if playing {
        let square = Rect::from_center_size(glyph_centre, egui::vec2(12.0, 12.0));
        painter.rect_filled(square, 3.0, ink);
    } else {
        let (half_height, left, right) = (7.0, -4.0, 6.0);
        painter.add(Shape::convex_polygon(
            vec![
                glyph_centre + egui::vec2(left, -half_height),
                glyph_centre + egui::vec2(right, 0.0),
                glyph_centre + egui::vec2(left, half_height),
            ],
            ink,
            Stroke::NONE,
        ));
    }
    paint_focus(ui, &response, rect, radius);
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(16.0),
        ink,
    );
    let response = response.on_hover_text("Space");
    audio_clicked(&response)
}

/// A pointer press can predate the current device. Screen readers address
/// the specific button and a held Space or Enter must trigger it only once.
pub(crate) fn audio_clicked(response: &Response) -> bool {
    if !response.clicked() {
        return false;
    }
    let pointer = response.clicked_by(egui::PointerButton::Primary);
    let focused = response.has_focus();
    (pointer && crate::focus::current_release(&response.ctx))
        || response.ctx.input(|input| {
            input.has_accesskit_action_request(response.id, egui::accesskit::Action::Click)
                || (focused && (space_was_pressed(input) || pressed_once(input, egui::Key::Enter)))
        })
}

/// Whether Space was pressed in this frame. The repeats of a held key do not count.
#[must_use]
pub fn space_was_pressed(input: &egui::InputState) -> bool {
    pressed_once(input, egui::Key::Space)
}

fn pressed_once(input: &egui::InputState, button: egui::Key) -> bool {
    input.events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key, pressed: true, repeat: false, ..
            } if *key == button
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
    name: impl Into<String>,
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
/// [`drop_down`] list with this `response`. Returns whether it had keyboard focus to pass on.
#[must_use]
pub fn leave_list(ui: &egui::Ui, response: &egui::Response) -> bool {
    ui.data_mut(|data| data.remove_temp(open_by_key(response.id))) == Some(true)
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
