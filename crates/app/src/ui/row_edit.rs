//! What the user does to a row, and how that gets to the model.

use std::sync::Arc;

use eframe::egui;
use syzygy_engine::Tempo;

use super::Section;
use super::handle::pass_to_handle;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_document::instrument::shelf::Shelf;
use syzygy_document::instrument::{MadeInstrument, SoundId};
use syzygy_document::model::{Model, RowId, SoundChoice};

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
        now: Arc<MadeInstrument>,
    },
    /// A copy of the sound that was selected when Duplicate was pressed.
    DuplicateSound(SoundId),
    /// A sound to add from the kit.
    AddPreset(Preset),
    /// The sound to remove. A shared instrument can lose another sound first.
    RemoveSound(SoundId),
    /// A different sound was chosen from the list.
    SetSound(SoundChoice),
    /// The remove button.
    Remove,
    /// The row was moved, by its handle, to this place in the list.
    MoveTo(usize),
}

impl RowEdit {
    /// Finish edits and choices before changing sound positions or track order.
    fn turn(&self) -> u8 {
        match self {
            // Replace first so changes for the previous sound cannot follow it.
            Self::EditInstrument { before, now } if !before.sounds.same_sound_ids(&now.sounds) => 0,
            Self::EditInstrument { .. } => 1,
            Self::CycleStep(_)
            | Self::ClearStep(_)
            | Self::SetLength(_)
            | Self::SetNotation(_)
            | Self::SetOwnBpm(_)
            | Self::MakeInstrument
            | Self::DuplicateSound(_)
            | Self::AddPreset(_)
            | Self::SetSound(_) => 2,
            Self::RemoveSound(_) => 3,
            Self::Remove | Self::MoveTo(_) => 4,
        }
    }
}

/// Makes the edits of one frame, each on the row it came from.
pub(super) fn apply_edits(
    ui: &egui::Ui,
    model: &mut Model,
    shelf: &Shelf,
    mut edits: Vec<(RowId, RowEdit)>,
) {
    // There can be several: a click on one control ends the typing
    // in another, maybe of another track with the same instrument.
    edits.sort_by_key(|(_, edit)| edit.turn());
    for (id, edit) in edits {
        let Some(index) = model.place_of(id) else {
            continue;
        };
        apply(model, shelf, index, &edit);
        // The track that is in that place now, or the last one.
        let Some(row) = model.rows.get(index).or(model.rows.last()) else {
            continue;
        };
        match edit {
            RowEdit::EditInstrument { .. } => {
                row.instrument.made().into_iter().for_each(|made| {
                    syzygy::maker::DraftId::finish_press(ui.ctx(), made);
                });
            }
            // Not to its remove button: a key that is held would remove one after another.
            RowEdit::Remove => pass_to_handle(ui.ctx(), row.id),
            // Only now does the track have an instrument that can be changed.
            RowEdit::MakeInstrument => Section::Instrument.reveal(ui.ctx(), row.id),
            _ => {}
        }
    }
}

/// Hands a row edit to the model. A new instrument is not called like one of `shelf`.
fn apply(model: &mut Model, shelf: &Shelf, row: usize, edit: &RowEdit) {
    match edit {
        RowEdit::MakeInstrument => model.make_instrument(row, &|name| shelf.has(name)),
        RowEdit::EditInstrument { before, now } => model.edit_instrument(row, before, now),
        RowEdit::DuplicateSound(id) => {
            if let Some(track) = model.rows.get(row)
                && track.instrument.sounds().id(track.sound.variant) == *id
            {
                model.add_sound(row);
            }
        }
        RowEdit::AddPreset(preset) => model.add_preset(row, Kit::shipped(), *preset),
        RowEdit::RemoveSound(id) => {
            if let Some(made) = model.made_of(row)
                && let Some(place) = made.sounds.place_of(*id)
            {
                model.remove_sound(row, place);
            }
        }
        RowEdit::CycleStep(step) => model.cycle_step(row, *step),
        RowEdit::ClearStep(step) => model.clear_step(row, *step),
        RowEdit::SetLength(length) => model.set_length(row, *length),
        RowEdit::SetNotation(text) => model.set_notation(row, text),
        RowEdit::SetOwnBpm(own_bpm) => model.set_own_bpm(row, *own_bpm),
        RowEdit::SetSound(sound) => model.set_sound(row, sound.clone()),
        RowEdit::Remove => model.remove_row(row),
        RowEdit::MoveTo(place) => model.move_row(row, *place),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use syzygy_document::fixtures::{four_tracks, knob, row, shared_ride};

    fn after_frame(model: Model, mut edits: Vec<(RowId, RowEdit)>) -> Harness<'static, Model> {
        Harness::builder().build_ui_state(
            move |ui, model| apply_edits(ui, model, &Shelf::default(), std::mem::take(&mut edits)),
            model,
        )
    }

    #[test]
    fn a_drag_ending_after_removal_does_not_move_the_neighbour_or_drop_later_edits()
    -> Result<(), &'static str> {
        let model = four_tracks();
        let gone = row(&model, 0)?.id;
        let last = row(&model, 3)?.id;
        let edits = vec![
            (gone, RowEdit::Remove),
            (gone, RowEdit::MoveTo(2)),
            (last, RowEdit::MoveTo(0)),
        ];
        let mut expected = model.clone();
        expected.remove_row(0);
        expected.move_row(2, 0);
        assert_eq!(after_frame(model, edits).state(), &expected);
        Ok(())
    }

    #[test]
    fn a_duplicate_uses_the_same_frame_level_from_a_shared_row() -> Result<(), &'static str> {
        let model = shared_ride(1)?;
        let before = model.made_of(0).ok_or("no instrument")?;
        let mut now = before.as_ref().clone();
        *knob(&mut now.sounds.get_mut(0).design, "level")? = 0.36;
        let expected = now.sounds.get(0).design;
        assert_ne!(before.sounds.get(0).design, expected);
        let edits = vec![
            (
                row(&model, 0)?.id,
                RowEdit::DuplicateSound(before.sounds.id(0)),
            ),
            (
                row(&model, 1)?.id,
                RowEdit::EditInstrument {
                    before,
                    now: Arc::new(now),
                },
            ),
        ];
        let window = after_frame(model, edits);
        let after = window.state().made_of(0).ok_or("gone")?;
        assert_eq!(after.sounds.count(), 2);
        assert_eq!(after.sounds.get(1).design, expected);
        Ok(())
    }

    #[test]
    fn loading_another_bow_preset_retires_a_bell_edit_on_the_other_track()
    -> Result<(), &'static str> {
        use syzygy_engine::{Articulation, Instrument};

        let model = shared_ride(1)?;
        let before = model.made_of(0).ok_or("no Ride")?;
        let mut bell = before.as_ref().clone();
        bell.sounds
            .get_mut(0)
            .set_articulation(Some(Articulation::RideBell));
        assert_eq!(bell.sounds.get(0).key.number(), 53);

        let mut loaded = before.as_ref().clone();
        let dark = Kit::shipped().sounds(Instrument::Ride).get(1);
        *loaded.sounds.get_mut(0) = dark.clone();
        loaded.sounds.mark_replaced(0);
        let edit = |now| RowEdit::EditInstrument {
            before: Arc::clone(&before),
            now: Arc::new(now),
        };
        let edits = vec![
            (row(&model, 0)?.id, edit(bell)),
            (row(&model, 1)?.id, edit(loaded)),
        ];
        let window = after_frame(model, edits);
        let after = row(window.state(), 0)?.selected_sound();
        assert_eq!(after.key.number(), 51);
        assert_eq!(after, dark);
        Ok(())
    }
}
