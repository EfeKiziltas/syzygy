//! The handle that a track is dragged by, and the drag itself.

use eframe::egui::{
    self, Color32, CursorIcon, EventFilter, Rect, Role, Sense, Stroke, Theme, WidgetInfo,
};

use super::control_name;
use crate::reorder::{self, Extent};
use syzygy::focus::{Reminder, pass_to};
use syzygy::theme;
use syzygy::widgets::paint_focus;
use syzygy_document::model::RowId;

/// The width of the handle that a track is dragged by.
const GRIP_WIDTH: f32 = 16.0;
/// How thick the line that shows where a dragged track would land is.
pub(super) const DROP_LINE_WIDTH: f32 = 3.0;
/// How near to the top or bottom of the list, in points, a dragged handle
/// must be for the list to scroll.
pub(super) const AUTO_SCROLL_MARGIN: f32 = 40.0;
/// How fast the list scrolls, in points a second, with the handle at the very edge.
const AUTO_SCROLL_SPEED: f32 = 900.0;

/// What the user is doing with the handle of a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Grip {
    /// Nothing, or a drag that was cancelled with Escape.
    Resting,
    /// The row is being dragged.
    Held,
    /// The row was let go of in this frame, to be dropped where the pointer is.
    Dropped,
}

/// What a row's handle says after one frame.
pub(super) struct GripOutput {
    /// What is being done with the handle.
    pub(super) grip: Grip,
    /// The place that an arrow key asked for, if one did.
    pub(super) key_move: Option<usize>,
    /// Where it is, if it is to be shown.
    pub(super) shown: Option<Rect>,
}

/// A track being dragged, and where it would land.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drag {
    /// The place of the track now.
    pub(super) from: usize,
    /// The place it would take if it were let go of now.
    pub(super) to: usize,
    /// It was let go of in this frame.
    pub(super) dropped: bool,
    /// The height of the pointer.
    pub(super) pointer: f32,
}

/// The drag in progress or just ended, from what every handle did and where the cards are.
///
/// `grabs` say, for each card, how far its hold is below the pointer where
/// its handle was grabbed, so the card is moved as if held at that point.
/// `None` when no handle is held, or when the pointer is not known.
pub(super) fn drag_of(
    ctx: &egui::Context,
    grips: &[Grip],
    cards: &[Extent],
    grabs: &[f32],
) -> Option<Drag> {
    let from = grips.iter().position(|grip| *grip != Grip::Resting)?;
    let pointer = ctx.input(|input| input.pointer.interact_pos())?.y;
    let grab = grabs.get(from).copied().unwrap_or_default();
    Some(Drag {
        from,
        to: reorder::landing(cards, from, pointer + grab),
        dropped: grips.get(from) == Some(&Grip::Dropped),
        pointer,
    })
}

/// Draws the line that shows, at height `y`, where a dragged track would land.
///
/// The line is kept inside the list's visible area, so that it can be seen
/// when the track would land first or last.
pub(super) fn paint_drop_line(ui: &egui::Ui, y: f32) {
    let colour = theme::palette(theme::theme_of(ui)).accent;
    let span = ui
        .max_rect()
        .shrink2(egui::vec2(f32::from(theme::SIDE_MARGIN), 0.0))
        .x_range();
    let view = ui.clip_rect();
    let lowest = view.top() + DROP_LINE_WIDTH / 2.0;
    let highest = (view.bottom() - DROP_LINE_WIDTH / 2.0).max(lowest);
    ui.painter().hline(
        span,
        y.clamp(lowest, highest),
        Stroke::new(DROP_LINE_WIDTH, colour),
    );
}

/// Scrolls the list while a dragged handle is near its top or bottom edge, the
/// faster the nearer the edge, as long as a card is cut off that way: there is
/// no use in scrolling to what is below the last card or above the first.
/// Asks for another frame so that it goes on when the pointer is held still.
///
/// Call it when the cards have been drawn, so that their extents are known.
pub(super) fn scroll_towards(ui: &egui::Ui, pointer: f32, cards: &[Extent]) {
    let view = ui.clip_rect();
    let first = cards.first().map_or(view.top(), |card| card.top);
    let last = cards
        .last()
        .map_or(view.bottom(), |card| card.bottom + theme::GRID);
    let reach = |depth: f32, room: f32| {
        if room > 0.0 {
            (depth / AUTO_SCROLL_MARGIN).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let up = reach(
        view.top() + AUTO_SCROLL_MARGIN - pointer,
        view.top() - first,
    );
    let down = reach(
        pointer - (view.bottom() - AUTO_SCROLL_MARGIN),
        last - view.bottom(),
    );
    if up > 0.0 || down > 0.0 {
        let seconds = ui.input(|input| input.stable_dt).min(0.1);
        // A positive delta shows more of what is above.
        let delta = egui::vec2(0.0, (up - down) * AUTO_SCROLL_SPEED * seconds);
        ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

/// How far the [hold](Extent::hold) of a row's card is below the pointer where its handle
/// was grabbed, so that a dragged card can be placed as if held there.
///
/// Worked out on the first frame of a drag and kept, in egui's temporary
/// memory under the handle's id, until the drag has ended.
pub(super) fn grab_of(ui: &egui::Ui, row: RowId, grip: Grip, card: Extent) -> f32 {
    let id = syzygy::focus::editor_id(ui, grip_id(row));
    let kept = ui.data(|data| data.get_temp::<f32>(id));
    if grip == Grip::Held {
        return kept.unwrap_or_else(|| {
            let pressed = ui.input(|input| input.pointer.press_origin().map(|at| at.y));
            let grab = pressed.map_or(0.0, |y| card.hold() - y);
            ui.data_mut(|data| data.insert_temp(id, grab));
            grab
        });
    }
    if kept.is_some() {
        ui.data_mut(|data| data.remove_temp::<f32>(id));
    }
    kept.unwrap_or_default()
}

/// What names the handle of a row for egui. It follows the row, not its place.
pub(super) fn grip_id(row: RowId) -> egui::Id {
    egui::Id::NULL.with(("track handle", row))
}

/// Puts the keyboard on the handle of `row`, as the control that was pressed goes
/// away or the track is new; but not if that was pressed with the mouse.
pub fn pass_to_handle(ctx: &egui::Context, row: RowId) {
    pass_to(ctx, grip_id(row));
}

/// That the handle of `row` is to be shown, where the arrow keys moved the row.
pub(super) fn to_be_shown(row: RowId) -> Reminder {
    Reminder::new(grip_id(row), "show the handle")
}

/// Whether the handle of `row` is being dragged.
pub(super) fn is_held(ctx: &egui::Context, row: RowId) -> bool {
    ctx.is_being_dragged(grip_id(row))
}

/// Works out what is being done with a handle: held, let go of, or cancelled.
///
/// egui ends a drag when Escape is pressed, and says so like a release; the
/// row must not be dropped then.
fn grip_of(ui: &egui::Ui, response: &egui::Response) -> Grip {
    let cancelled = ui.input(|input| input.key_pressed(egui::Key::Escape));
    match (response.dragged(), response.drag_stopped(), cancelled) {
        (true, _, _) => Grip::Held,
        (false, true, false) => Grip::Dropped,
        (false, true, true) | (false, false, _) => Grip::Resting,
    }
}

/// The handle at the left of a row: a grip to drag the row up or down by.
///
/// With the keyboard on it, the arrow keys up and down move the row one place
/// among the `count` rows, but not past either end and not while it is being
/// dragged. Starting a drag puts the keyboard on the
/// handle, so that it does not stay in a text field that is somewhere else
/// after the move, and the end of the drag takes it off again, so that the
/// shortcuts of the window work. The handle is named for the row, so the
/// keyboard stays with the track when it moves.
pub(super) fn grip_handle(
    ui: &mut egui::Ui,
    theme: Theme,
    index: usize,
    count: usize,
    row: RowId,
) -> GripOutput {
    let id = syzygy::focus::editor_id(ui, grip_id(row));
    let (_, rect) = ui.allocate_space(egui::vec2(GRIP_WIDTH, theme::CONTROL_HEIGHT));
    let response = ui.interact(rect, id, Sense::drag());
    let label = control_name(index, "handle");
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    // The tooltip is also what a screen reader is told about the handle.
    let response = response
        .on_hover_text("Drag to reorder, or use the up and down arrow keys")
        .on_hover_cursor(CursorIcon::Grab);
    if response.drag_started() {
        response.request_focus();
        // What an earlier drag left behind, say because its row was removed
        // while held, is not about this one: see `grab_of`.
        ui.data_mut(|data| data.remove_temp::<f32>(id));
    }
    // When it is over, the keyboard is nobody's, so that Space plays again.
    if response.drag_stopped() {
        response.surrender_focus();
    }
    let shown = to_be_shown(row).take(ui.ctx()).then_some(rect);
    if response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    let strength = if response.hovered() || response.has_focus() || response.dragged() {
        1.0
    } else {
        0.55
    };
    let colour = theme::palette(theme).text_muted.gamma_multiply(strength);
    paint_grip(ui.painter(), rect, colour);
    paint_focus(ui, &response, rect, 4.0);
    // The arrow keys are this handle's while it has the keyboard, and do not move the focus on.
    let arrows = EventFilter {
        vertical_arrows: true,
        ..EventFilter::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, arrows));
    // While the handle is being dragged the keys are taken and ignored, so that
    // a move by the keys cannot be made under a drag that may still be cancelled.
    let dragging = response.dragged();
    let pressed = |key| {
        response.has_focus()
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key))
            && !dragging
    };
    let place = if pressed(egui::Key::ArrowUp) {
        index.saturating_sub(1)
    } else if pressed(egui::Key::ArrowDown) {
        (index + 1).min(count.saturating_sub(1))
    } else {
        index
    };
    if place != index {
        to_be_shown(row).leave(ui.ctx());
    }
    GripOutput {
        grip: grip_of(ui, &response),
        key_move: (place != index).then_some(place),
        shown,
    }
}

/// Paints two columns of three dots in the middle of `rect`.
fn paint_grip(painter: &egui::Painter, rect: Rect, colour: Color32) {
    let centre = rect.center();
    for column in [-3.0, 3.0] {
        for line in [-6.0, 0.0, 6.0] {
            painter.circle_filled(centre + egui::vec2(column, line), 1.5, colour);
        }
    }
}
