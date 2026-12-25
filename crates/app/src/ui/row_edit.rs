//! What the user does to a row, and how that gets to the model.

use std::sync::Arc;

use eframe::egui;
use syzygy_engine::Tempo;

use super::handle::focus_handle;
use syzygy::instrument::MadeInstrument;
use syzygy::instrument::shelf::Shelf;
use syzygy::model::{Model, SoundChoice};
use syzygy::widgets::by_key;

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

/// Makes the edits of one frame, each with the place of its row, in their turns.
pub(super) fn apply_edits(
    ui: &egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    mut edits: Vec<(usize, RowEdit)>,
) {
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
}

/// Puts the keyboard on the handle of the track at `place`, or of the last one.
/// (Not on its remove button: a key that is held would remove one after another.)
fn focus_track(ctx: &egui::Context, model: &Model, place: usize) {
    if let Some(row) = model.rows.get(place).or(model.rows.last()) {
        focus_handle(ctx, row.id);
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
