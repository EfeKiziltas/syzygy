//! The section of a track that its instrument is changed in.

use std::sync::Arc;

use eframe::egui;

use super::handle::grip_id;
use super::pickers::Choices;
use super::tracks::RowEdit;
use super::{Request, Section, track_name};
use syzygy::instrument::MadeInstrument;
use syzygy::maker::{SoundEdit, focus_chosen_sound, instrument_maker};
use syzygy::maker_footer::{MINE, listen_button, shelf_footer};
use syzygy::model::{SoundChoice, TrackRow};
use syzygy::widgets::by_key;

/// What the user did in the section of a made instrument.
pub(super) struct MakerOutput {
    /// The changes for the model, in the order they are to be made.
    pub(super) edits: Vec<RowEdit>,
    /// The app has to do something.
    pub(super) request: Option<Request>,
    /// The track is to be heard once.
    pub(super) listen: bool,
}

/// The section of a row that its instrument is changed in, below the controls.
/// `audible` says whether the track is heard at all, by its mute and the solos.
pub(super) fn maker_section(
    ui: &mut egui::Ui,
    index: usize,
    row: &TrackRow,
    made: &Arc<MadeInstrument>,
    choices: &Choices<'_>,
    audible: bool,
) -> MakerOutput {
    let scope = track_name(index);
    let id = Section::Instrument.id(row.id).with("draft");
    let taken = |name: &str| {
        let mut others = choices.pattern.iter().filter(|other| *other != made);
        others.any(|other| other.name.as_str() == name)
    };
    let chosen = match row.sound {
        SoundChoice::Builtin(place) => Some(place),
        SoundChoice::Custom(_) => None,
    };
    let panel = instrument_maker(ui, id, &scope, made, chosen, &taken);
    // The buttons are about the instrument as it is now: the click on one of them
    // may be what ended the last change.
    let now = panel.made.clone().map(Arc::new);
    let now = now.as_ref().unwrap_or(made);
    let sound_edit = panel.sound.map(|edit| match edit {
        SoundEdit::Choose(place) => RowEdit::SetSound(SoundChoice::Builtin(place)),
        SoundEdit::Add => RowEdit::AddSound,
        SoundEdit::Remove(place) => RowEdit::RemoveSound(place),
    });
    let change = panel.made.map(|now| RowEdit::EditInstrument {
        before: Arc::clone(made),
        now,
    });
    let mut output = MakerOutput {
        edits: change.into_iter().chain(sound_edit).collect(),
        request: None,
        listen: false,
    };
    ui.horizontal_wrapped(|ui| {
        output.listen = listen_button(ui, &scope, audible);
        output.request = shelf_footer(ui, &scope, now, choices.shelf, MINE, &taken)
            .map(|choice| Request::Shelf(index, choice));
        // The button that was pressed is another one now.
        if output.request.is_some() && by_key(ui) {
            match chosen {
                Some(_) => focus_chosen_sound(ui.ctx(), id),
                None => focus_handle(ui, row),
            }
        }
        // Not while the mouse holds a knob, whose change would never arrive.
        let held = ui.ctx().dragged_id().is_some();
        if ui
            .button("Done")
            .accessible_name(format!("{scope} done with the instrument"))
            .clicked()
            && !held
        {
            Section::Instrument.set_open(ui.ctx(), row.id, false);
            if by_key(ui) {
                focus_handle(ui, row);
            }
        }
    });
    output
}

/// Puts the keyboard on the handle of a track.
fn focus_handle(ui: &egui::Ui, row: &TrackRow) {
    let handle = grip_id(row.id);
    ui.memory_mut(|memory| memory.request_focus(handle));
}
