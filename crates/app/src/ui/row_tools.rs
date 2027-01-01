//! The tools at the right of a track: volume, Mute, Solo, equalizer and remove.

use eframe::egui::{self, Align, Color32, Layout, Pos2, Rect, RichText};

use super::strip::volume_slider;
use super::{Section, control_name};
use syzygy::theme;
use syzygy::widgets::style_sliders;
use syzygy_document::model::TrackRow;

/// The width a track row keeps free at its right edge for its tools: the
/// volume slider, the Mute, Solo, equalizer and remove buttons, and the four
/// gaps between them (the gap is 8 points).
pub(super) const ROW_TOOLS_WIDTH: f32 =
    ROW_VOLUME_SLOT + ROW_EQ_BUTTON_WIDTH + 3.0 * theme::CONTROL_HEIGHT + 4.0 * theme::GRID;

/// The room for a track's volume slider and the number beside it. Wide enough
/// for "100%", the widest, or the row would grow and push the next rows' tools out.
const ROW_VOLUME_SLOT: f32 = 128.0;
/// The width of the button that opens a track's equalizer.
const ROW_EQ_BUTTON_WIDTH: f32 = 44.0;
/// The width of a track's compact volume slider.
const ROW_VOLUME_WIDTH: f32 = 56.0;

/// Draws the tools of a row at the right end of `line`, left to right: the
/// volume, Mute, Solo, the button that opens the equalizer, and the remove
/// button, which is what the result says was clicked.
///
/// Everything has a fixed width, so the group is exactly [`ROW_TOOLS_WIDTH`]
/// wide and lines up from row to row.
pub(super) fn row_tools(
    ui: &mut egui::Ui,
    line: Rect,
    index: usize,
    row: &mut TrackRow,
    accent: Color32,
) -> bool {
    let tools = Rect::from_min_size(
        Pos2::new(line.right() - ROW_TOOLS_WIDTH, line.top()),
        egui::vec2(ROW_TOOLS_WIDTH, theme::CONTROL_HEIGHT),
    );
    let builder = egui::UiBuilder::new()
        .max_rect(tools)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, |ui| {
        volume_slot(ui, index, row, accent);
        // Little padding: the widest letter (an M) and the × must still fit in
        // their squares, or the group would grow past its width and push the
        // tools of the rows below out of line.
        ui.spacing_mut().button_padding.x = 4.0;
        mute_and_solo(ui, index, row);
        equalizer_button(ui, index, row);
        remove_button(ui, index)
    })
    .inner
}

/// The volume slider of a row, in a slot of its own.
fn volume_slot(ui: &mut egui::Ui, index: usize, row: &mut TrackRow, accent: Color32) {
    let theme = theme::theme_of(ui);
    // The slot is kept at its full width (egui would take only what is used),
    // so the buttons after it do not move when the number beside the slider
    // gets longer or shorter.
    let slot = egui::vec2(ROW_VOLUME_SLOT, theme::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(slot);
        ui.spacing_mut().slider_width = ROW_VOLUME_WIDTH;
        style_sliders(ui, theme, Some(accent));
        volume_slider(ui, &mut row.strip.volume, control_name(index, "volume"));
    });
}

/// The Mute and Solo buttons of a row.
fn mute_and_solo(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let theme = theme::theme_of(ui);
    let mute = theme::mute_look(theme);
    let solo = theme::solo_look(theme);
    if toggle_button(
        ui,
        "M",
        row.muted,
        mute,
        &control_name(index, "mute"),
        "Mute this track",
    ) {
        row.muted = !row.muted;
    }
    if toggle_button(
        ui,
        "S",
        row.solo,
        solo,
        &control_name(index, "solo"),
        "Solo: hear only the soloed tracks",
    ) {
        row.solo = !row.solo;
    }
}

/// The button that opens and closes the equalizer of a row.
fn equalizer_button(ui: &mut egui::Ui, index: usize, row: &TrackRow) {
    let open = Section::Equalizer.is_open(ui.ctx(), row.id);
    // Something set behind the closed section is shown in bold.
    let label = RichText::new("EQ");
    let label = if row.strip.eq.is_flat() {
        label
    } else {
        label.strong()
    };
    let toggle = ui
        .add_sized(
            [ROW_EQ_BUTTON_WIDTH, theme::CONTROL_HEIGHT],
            egui::Button::selectable(open, label).frame_when_inactive(true),
        )
        .on_hover_text("Show the equalizer")
        .accessible_name(control_name(index, "equalizer"));
    if toggle.clicked() {
        Section::Equalizer.set_open(ui.ctx(), row.id, !open);
    }
}

/// The button that removes a row. Returns whether it was clicked.
fn remove_button(ui: &mut egui::Ui, index: usize) -> bool {
    let number = index + 1;
    ui.add(
        egui::Button::new("×").min_size(egui::vec2(theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT)),
    )
    .on_hover_text("Remove this track")
    .accessible_name(format!("Remove track {number}"))
    .clicked()
}

/// A square toggle button with one letter, such as Mute or Solo. While it is
/// `on` it is filled as `look` says. Returns whether it was clicked.
fn toggle_button(
    ui: &mut egui::Ui,
    letter: &str,
    on: bool,
    look: theme::ToggleLook,
    name: &str,
    help: &str,
) -> bool {
    let saved = ui.visuals().selection;
    let selection = &mut ui.visuals_mut().selection;
    selection.bg_fill = look.fill;
    selection.stroke.color = look.ink;
    let response = ui
        .add_sized(
            [theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT],
            egui::Button::selectable(on, letter).frame_when_inactive(true),
        )
        .on_hover_text(help)
        .accessible_name(name);
    ui.visuals_mut().selection = saved;
    syzygy::focus::hold_play_on_press(&response);
    response.clicked()
}
