//! The list of tracks, and one track of it.

use std::sync::Arc;

use eframe::egui::{
    self, Align, Color32, ComboBox, Layout, Pos2, Rect, RichText, ScrollArea, TextEdit, TextStyle,
    Theme,
};
use syzygy_audio::{MAX_TRACKS, Start};
use syzygy_engine::Tempo;

use super::handle::{
    Grip, drag_of, grab_of, grip_handle, grip_id, is_held, paint_drop_line, scroll_towards,
};
use super::maker_section::maker_section;
use super::overview::overview_panel;
use super::pickers::{
    Choices, SoundPick, instrument_picker, length_buttons, own_tempo_controls, sound_picker,
    step_picker,
};
use super::steps::step_grid;
use super::strip::{StripPart, channel_strip};
use super::{Section, control_name, glass_card, track_name};
use crate::reorder::{self, Extent};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{MadeInstrument, Name, Voice};
use syzygy::model::{Model, OverviewCache, Position, RowId, SoundChoice, TrackRow, playhead_step};
use syzygy::theme;
use syzygy::widgets::{by_key, drop_down, instrument_dot, problem_line, scroll_to_focus};

/// The width a track row keeps free at its right edge for its tools: the
/// volume slider, the Mute, Solo, equalizer and remove buttons, and the four
/// gaps between them (the gap is 8 points).
const ROW_TOOLS_WIDTH: f32 =
    ROW_VOLUME_SLOT + ROW_EQ_BUTTON_WIDTH + 3.0 * theme::CONTROL_HEIGHT + 4.0 * theme::GRID;

/// The room for a track's volume slider and the number beside it. Wide enough
/// for "100%", the widest, or the row would grow and push the next rows' tools out.
const ROW_VOLUME_SLOT: f32 = 128.0;
/// The width of the button that opens a track's equalizer.
const ROW_EQ_BUTTON_WIDTH: f32 = 44.0;
/// The width of a track's compact volume slider.
const ROW_VOLUME_WIDTH: f32 = 56.0;
/// How tall the list of a new instrument gets before it scrolls: all of it shows.
const NEW_LIST_HEIGHT: f32 = 420.0;
/// How strongly the card of a track that is being dragged is drawn.
const DRAGGED_OPACITY: f32 = 0.45;

/// Something the user did to a row that needs the [`Model`] to act on it.
pub(super) enum RowEdit {
    /// Left click on the step with this index.
    CycleStep(usize),
    /// Right click on the step with this index.
    ClearStep(usize),
    /// The new cell length.
    SetLength(usize),
    /// New text in the notation field.
    SetNotation(String),
    /// A new own tempo, or `None` to follow the master tempo again.
    SetOwnBpm(Option<Tempo>),
    /// The track is to get an instrument of its own to change.
    MakeInstrument,
    /// The instrument that somebody made was changed.
    EditInstrument {
        /// What it was when this frame began.
        before: Arc<MadeInstrument>,
        /// What it is now.
        now: MadeInstrument,
    },
    /// One more sound for that instrument.
    AddSound,
    /// The sound at this place is to go from that instrument.
    RemoveSound(usize),
    /// A different sound was chosen from the list.
    SetSound(SoundChoice),
    /// The remove button.
    Remove,
    /// The row was moved, by its handle, to this place in the list.
    MoveTo(usize),
}

impl RowEdit {
    /// When it is made among the edits of one frame, the lowest first. All of
    /// them go by the places on screen: a change of an instrument needs those of
    /// its sounds, and every edit needs those of the tracks.
    fn turn(&self) -> u8 {
        match self {
            Self::EditInstrument { .. } => 0,
            Self::Remove | Self::MoveTo(_) => 2,
            _ => 1,
        }
    }
}

/// What a row asks for after one frame.
struct RowOutput {
    /// Where the card of the row is on screen.
    card: Extent,
    /// What is being done with the row's handle.
    grip: Grip,
    /// How far the hold of the card is below the pointer where the handle
    /// was grabbed; zero when it is not held.
    grab: f32,
    /// The changes for the model, in the order they were made.
    edits: Vec<RowEdit>,
    /// What this row asks the app for, if anything.
    request: Option<Request>,
    /// The track is to be heard once.
    listen: bool,
}

/// Which row is drawn.
#[derive(Clone, Copy)]
struct RowPlace {
    /// Its place in the list, from the top.
    index: usize,
    /// How many rows there are.
    count: usize,
    /// Whether the track is heard, by its mute and the solos.
    audible: bool,
}

/// What the user asked for that the app has to do: it is about files, or there is
/// something to tell the user about it.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Load a WAV file for the track in this place.
    LoadSound(usize),
    /// Keep the instrument of the track in this place with the user's own.
    Keep(usize),
    /// Keep the instrument of the track in this place under this new name.
    KeepAs(usize, Name),
    /// Take this one off the user's own.
    Forget(Arc<MadeInstrument>),
    /// Add a track with a new instrument made from this start.
    NewInstrument(Start),
}

/// What the track list says after one frame.
pub struct TrackListOutput {
    /// What the app has to do, if anything.
    pub request: Option<Request>,
    /// The track that is to be heard once: the user asked for it, or changed
    /// what it sounds like while the groove is stopped.
    pub hear: Option<RowId>,
}

/// Draws one row per track, the ways to add one and the overview.
///
/// `position` is the playback position in beats while playing, `None` otherwise.
/// `shelf` has the instruments that can be chosen besides the kit.
pub fn track_list(
    ui: &mut egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    position: Option<Position>,
    overview: &mut OverviewCache,
) -> TrackListOutput {
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = theme::GRID;
                    let mut edits = Vec::new();
                    let mut request = None;
                    let mut listen = None;
                    // The rows that the user did something to, as they sounded before.
                    let mut touched = Vec::new();
                    let audible: Vec<bool> = (0..model.rows.len())
                        .map(|index| model.is_audible(index))
                        .collect();
                    let choices = Choices {
                        pattern: model.made_instruments(),
                        shelf,
                    };
                    let mut cards = Vec::with_capacity(model.rows.len());
                    let mut grips = Vec::with_capacity(model.rows.len());
                    let mut grabs = Vec::with_capacity(model.rows.len());
                    let master_bpm = model.bpm;
                    let count = model.rows.len();
                    for (index, row) in model.rows.iter_mut().enumerate() {
                        let playhead =
                            position.map(|position| playhead_step(position.of_track(index), row));
                        let before = row.voice();
                        let place = RowPlace {
                            index,
                            count,
                            audible: audible.get(index) == Some(&true),
                        };
                        let output = row_ui(ui, place, row, &choices, master_bpm, playhead);
                        if !output.edits.is_empty() || row.voice() != before {
                            touched.push((row.id, before));
                        }
                        listen = output.listen.then_some(row.id).or(listen);
                        request = output.request.or(request);
                        cards.push(output.card);
                        grips.push(output.grip);
                        grabs.push(output.grab);
                        edits.extend(output.edits.into_iter().map(|edit| (index, edit)));
                    }
                    let drag = drag_of(ui.ctx(), &grips, &cards, &grabs);
                    if let Some(drag) = drag.filter(|drag| !drag.dropped) {
                        let half_gap = theme::GRID / 2.0;
                        if let Some(y) = reorder::drop_line(&cards, drag.from, drag.to, half_gap) {
                            paint_drop_line(ui, y);
                        }
                    }
                    let dropped = drag.filter(|drag| drag.dropped);
                    edits.extend(dropped.map(|drag| (drag.from, RowEdit::MoveTo(drag.to))));
                    // There can be several: a click on one control ends the typing
                    // in another, maybe of another track with the same instrument.
                    edits.sort_by_key(|(_, edit)| edit.turn());
                    let by_key = by_key(ui);
                    for (index, edit) in edits {
                        let removed_by_key = matches!(edit, RowEdit::Remove) && by_key;
                        apply(model, shelf, index, edit);
                        if removed_by_key {
                            focus_track(ui.ctx(), model, index);
                        }
                    }
                    let changed = position
                        .is_none()
                        .then(|| first_changed(model, &touched))
                        .flatten();
                    let new = add_controls(ui, model);
                    request = new.map(Request::NewInstrument).or(request);
                    overview_panel(ui, overview, model, position.map(|position| position.beats));
                    ui.add_space(theme::GRID);
                    scroll_to_focus(ui);
                    if let Some(drag) = drag.filter(|drag| !drag.dropped) {
                        scroll_towards(ui, drag.pointer, &cards);
                    }
                    TrackListOutput {
                        request,
                        hear: listen.or(changed),
                    }
                })
                .inner
        })
        .inner
}

/// The first of the `touched` rows that does not sound as it did.
fn first_changed(model: &Model, touched: &[(RowId, Voice)]) -> Option<RowId> {
    let changed = touched.iter().find(|(id, before)| {
        let mut rows = model.rows.iter();
        rows.any(|row| row.id == *id && row.voice() != *before)
    });
    changed.map(|(id, _)| *id)
}

/// Why no track can be added.
fn no_room() -> String {
    format!("A pattern has at most {MAX_TRACKS} tracks")
}

/// The button that adds a track, and the list that adds one with a new
/// instrument. Returns the start that was picked for such a one.
fn add_controls(ui: &mut egui::Ui, model: &mut Model) -> Option<Start> {
    let has_room = model.rows.len() < MAX_TRACKS;
    ui.horizontal(|ui| {
        ui.add_space(f32::from(theme::SIDE_MARGIN));
        if ui
            .add_enabled(has_room, egui::Button::new("Add track"))
            .on_disabled_hover_text(no_room())
            .clicked()
        {
            model.add_row();
        }
        ui.add_enabled_ui(has_room, new_instrument_list).inner
    })
    .inner
}

/// The list of what a new instrument can start from.
fn new_instrument_list(ui: &mut egui::Ui) -> Option<Start> {
    let list = ComboBox::from_id_salt("new instrument")
        .selected_text("New instrument")
        .height(NEW_LIST_HEIGHT);
    let picked = drop_down(ui, list, "New instrument", |ui| {
        ui.label(RichText::new("Start from a").small().weak());
        let clicked = |start: &Start| ui.selectable_label(false, start.name()).clicked();
        Start::ALL.into_iter().filter(clicked).last()
    });
    picked.response.on_disabled_hover_text(no_room());
    picked.inner
}

/// Puts the keyboard on the handle of the track at `place`, or of the last one.
/// (Not on its remove button: a key that is held would remove one after another.)
fn focus_track(ctx: &egui::Context, model: &Model, place: usize) {
    if let Some(row) = model.rows.get(place).or(model.rows.last()) {
        ctx.memory_mut(|memory| memory.request_focus(grip_id(row.id)));
    }
}

/// Hands a row edit to the model. A new instrument is not called like one of `shelf`.
fn apply(model: &mut Model, shelf: &Shelf, row: usize, edit: RowEdit) {
    match edit {
        RowEdit::MakeInstrument => model.make_instrument(row, &|name| shelf.has(name)),
        RowEdit::EditInstrument { before, now } => model.edit_instrument(row, &before, &now),
        RowEdit::AddSound => model.add_sound(row),
        RowEdit::RemoveSound(place) => model.remove_sound(row, place),
        RowEdit::CycleStep(step) => model.cycle_step(row, step),
        RowEdit::ClearStep(step) => model.clear_step(row, step),
        RowEdit::SetLength(length) => model.set_length(row, length),
        RowEdit::SetNotation(text) => model.set_notation(row, &text),
        RowEdit::SetOwnBpm(own_bpm) => model.set_own_bpm(row, own_bpm),
        RowEdit::SetSound(sound) => model.set_sound(row, sound),
        RowEdit::Remove => model.remove_row(row),
        RowEdit::MoveTo(place) => model.move_row(row, place),
    }
}

/// Draws one track. Instrument and step-duration choices change the row directly.
///
/// Everything in the row is named for the row, not for its place, so that
/// what egui keeps for a widget (the cursor and undo history of the notation
/// field, say) stays with its track when the track moves. While the row's
/// handle is being dragged the whole card is drawn faintly.
fn row_ui(
    ui: &mut egui::Ui,
    place: RowPlace,
    row: &mut TrackRow,
    choices: &Choices<'_>,
    master_bpm: Tempo,
    playhead: Option<usize>,
) -> RowOutput {
    let RowPlace {
        index,
        count,
        audible,
    } = place;
    let mut listen = false;
    let mut toggle_panel = false;
    let mut edits = Vec::new();
    let mut request = None;
    let mut grip = Grip::Resting;
    let mut reveal = false;
    let theme = theme::theme_of(ui);
    let accent = theme::instrument_accent(&row.instrument, theme);
    let builder = egui::UiBuilder::new().scope_id(egui::Id::NULL.with(("row", row.id)));
    let card = ui.scope_builder(builder, |ui| {
        if is_held(ui.ctx(), row.id) {
            ui.multiply_opacity(DRAGGED_OPACITY);
        }
        glass_card(ui, theme, |ui| {
            ui.spacing_mut().item_spacing.y = theme::GRID;
            // The tools sit in a fixed place at the card's right edge, found from
            // the edge and not from where the controls on the left ended, so they
            // line up from row to row however the controls wrap. The controls wrap
            // in the room that is left, with a gap before the volume slider.
            ui.horizontal_top(|ui| {
                let line = ui.available_rect_before_wrap();
                let controls_width = (line.width() - ROW_TOOLS_WIDTH - theme::GRID).max(0.0);
                let controls = ui
                    .allocate_ui_with_layout(
                        egui::vec2(controls_width, 0.0),
                        Layout::left_to_right(Align::Center).with_main_wrap(true),
                        |ui| row_controls(ui, theme, (index, count), row, choices, master_bpm),
                    )
                    .inner;
                grip = controls.grip;
                edits = controls.edits;
                request = controls.request;
                toggle_panel = controls.toggle_panel;
                let tools = Rect::from_min_size(
                    Pos2::new(line.right() - ROW_TOOLS_WIDTH, line.top()),
                    egui::vec2(ROW_TOOLS_WIDTH, theme::CONTROL_HEIGHT),
                );
                let builder = egui::UiBuilder::new()
                    .max_rect(tools)
                    .layout(Layout::left_to_right(Align::Center));
                let removed = ui
                    .scope_builder(builder, |ui| row_tools(ui, index, row, accent))
                    .inner;
                if removed {
                    edits.push(RowEdit::Remove);
                }
            });
            if Section::Equalizer.is_open(ui.ctx(), row.id) {
                ui.horizontal_wrapped(|ui| {
                    let scope = track_name(index);
                    channel_strip(
                        ui,
                        theme,
                        &mut row.strip,
                        &scope,
                        Some(accent),
                        StripPart::Equalizer,
                    );
                });
            } else {
                // What comes below stays the same control for egui, so that a number
                // that is typed there counts when the button closes this.
                ui.skip_ahead_auto_ids(1);
            }
            if let Some(made) = row.instrument.made()
                && Section::Instrument.is_open(ui.ctx(), row.id)
            {
                let output = maker_section(ui, index, row, made, choices, audible);
                listen = output.listen;
                edits.extend(output.edits);
                if output.request.is_some() {
                    request = output.request;
                }
                reveal = Section::Instrument.take_reveal(ui.ctx(), row.id);
            }
            // Only now: a panel that closes is drawn once more, so that what was
            // last done in it counts.
            if toggle_panel {
                toggle_instrument_panel(ui.ctx(), row.id);
            }
            problem_line(ui, row.notation_error.as_ref());
            edits.extend(step_grid(ui, index, row, master_bpm, playhead));
        });
    });
    if reveal {
        card.response.scroll_to_me(None);
    }
    let rect = card.response.rect;
    let card = Extent {
        top: rect.top(),
        bottom: rect.bottom(),
    };
    RowOutput {
        card,
        grip,
        grab: grab_of(ui, row.id, grip, card),
        edits,
        request,
        listen,
    }
}

/// Opens the instrument panel of `row`, or closes it.
fn toggle_instrument_panel(ctx: &egui::Context, row: RowId) {
    if Section::Instrument.is_open(ctx, row) {
        Section::Instrument.set_open(ctx, row, false);
    } else {
        Section::Instrument.reveal(ctx, row);
    }
    // The card was drawn as it was.
    ctx.request_repaint();
}

/// What the wrapped controls at the left of a row say after one frame.
struct RowControls {
    /// What is being done with the row's handle.
    grip: Grip,
    /// The changes for the model, in the order they were made.
    edits: Vec<RowEdit>,
    /// What this row asks the app for, if anything.
    request: Option<Request>,
    /// The instrument panel is to open or close.
    toggle_panel: bool,
}

/// The controls of a row from its handle to its last button, in the order
/// they are drawn.
fn row_controls(
    ui: &mut egui::Ui,
    theme: Theme,
    (index, count): (usize, usize),
    row: &mut TrackRow,
    choices: &Choices<'_>,
    master_bpm: Tempo,
) -> RowControls {
    let handle = grip_handle(ui, theme, index, count, row.id);
    let mut controls = RowControls {
        grip: handle.grip,
        edits: handle.key_move.map(RowEdit::MoveTo).into_iter().collect(),
        request: None,
        toggle_panel: false,
    };
    instrument_dot(ui, theme, &row.instrument);
    if instrument_picker(ui, index, row, choices) {
        controls.edits.push(RowEdit::MakeInstrument);
    }
    match sound_picker(ui, index, row) {
        Some(SoundPick::Choose(sound)) => controls.edits.push(RowEdit::SetSound(sound)),
        Some(SoundPick::LoadFile) => controls.request = Some(Request::LoadSound(index)),
        None => {}
    }
    step_picker(ui, index, row);
    let edits = &mut controls.edits;
    edits.extend(own_tempo_controls(ui, index, row.own_bpm, master_bpm));
    edits.extend(length_buttons(ui, index, row.cell.len().get()).map(RowEdit::SetLength));
    edits.extend(notation_field(ui, index, row).map(RowEdit::SetNotation));
    if row.instrument.made().is_some() {
        controls.toggle_panel = panel_button(ui, index, row.id);
    }
    controls
}

/// The button that shows whether the instrument panel is open. Returns whether
/// it is to open or close.
fn panel_button(ui: &mut egui::Ui, index: usize, row: RowId) -> bool {
    let open = Section::Instrument.is_open(ui.ctx(), row);
    let button = egui::Button::selectable(open, "Edit instrument")
        .frame_when_inactive(true)
        .wrap_mode(egui::TextWrapMode::Extend);
    // Not while the mouse holds a knob, whose change would never arrive.
    let held = ui.ctx().dragged_id().is_some();
    ui.add(button)
        .accessible_name(control_name(index, "edit the instrument"))
        .clicked()
        && !held
}

/// The notation text field. Says the new text if it was edited.
///
/// Its id is the row's, so the cursor and the undo history stay with the track.
fn notation_field(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<String> {
    let mut draft = row.notation.clone();
    let response = ui.add(
        TextEdit::singleline(&mut draft)
            .id(egui::Id::NULL.with(("notation", row.id)))
            .font(TextStyle::Monospace)
            .desired_width(128.0),
    );
    let changed = response.changed();
    response.accessible_name(control_name(index, "notation"));
    changed.then_some(draft)
}

/// The tools at the right of a row, left to right: the volume, Mute, Solo, the
/// button that opens the equalizer, and the remove button, which is what the
/// result says was clicked.
///
/// Everything has a fixed width, so the group is exactly [`ROW_TOOLS_WIDTH`]
/// wide and lines up from row to row.
fn row_tools(ui: &mut egui::Ui, index: usize, row: &mut TrackRow, accent: Color32) -> bool {
    let theme = theme::theme_of(ui);
    let eq_open = Section::Equalizer.is_open(ui.ctx(), row.id);
    // The volume gets a slot of its own, kept at its full width (egui
    // would take only what is used), so the buttons after it do not
    // move when the number beside the slider gets longer or shorter.
    let slot = egui::vec2(ROW_VOLUME_SLOT, theme::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(slot);
        ui.spacing_mut().slider_width = ROW_VOLUME_WIDTH;
        let scope = track_name(index);
        let part = StripPart::Volume;
        channel_strip(ui, theme, &mut row.strip, &scope, Some(accent), part);
    });
    // Little padding: the widest letter (an M) and the × must still fit in
    // their squares, or the group would grow past its width and push the
    // tools of the rows below out of line.
    ui.spacing_mut().button_padding.x = 4.0;
    let number = index + 1;
    let mute = theme::mute_look(theme);
    let solo = theme::solo_look(theme);
    if toggle_button(ui, "M", row.muted, mute, &control_name(index, "mute")) {
        row.muted = !row.muted;
    }
    if toggle_button(ui, "S", row.solo, solo, &control_name(index, "solo")) {
        row.solo = !row.solo;
    }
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
            egui::Button::selectable(eq_open, label).frame_when_inactive(true),
        )
        .on_hover_text("Show the equalizer")
        .accessible_name(control_name(index, "equalizer"));
    if toggle.clicked() {
        Section::Equalizer.set_open(ui.ctx(), row.id, !eq_open);
    }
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
        .accessible_name(name);
    ui.visuals_mut().selection = saved;
    response.clicked()
}
