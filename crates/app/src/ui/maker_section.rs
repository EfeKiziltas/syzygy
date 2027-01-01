//! The section of a track that its instrument is changed in.

use std::sync::Arc;

use eframe::egui;

use super::handle::pass_to_handle;
use super::pickers::Choices;
use super::row_edit::RowEdit;
use super::{Request, Section, track_name};
use syzygy::maker::{Parts, SoundEdit, instrument_maker, pass_to_chosen_sound};
use syzygy::maker_footer::{listen_button, shelf_footer};
use syzygy_document::instrument::MadeInstrument;
use syzygy_document::instrument::kit::Kit;
use syzygy_document::model::{SoundChoice, TrackRow};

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
        choices
            .pattern
            .iter()
            .any(|(_, other)| other != made && other.name.as_str() == name)
    };
    let chosen = row.sound.file.is_none().then_some(row.sound.variant);
    let panel = instrument_maker(
        ui,
        id,
        &scope,
        made,
        Parts::All(&taken),
        chosen,
        Kit::shipped(),
    );
    // The buttons are about the instrument as it is now: the click on one of them
    // may be what ended the last change.
    let changed = panel.made.map(Arc::new);
    let now = changed.as_ref().unwrap_or(made);
    let sound_edit = panel.sound.map(|edit| match edit {
        SoundEdit::Choose(place) => RowEdit::SetSound(SoundChoice::builtin(place)),
        SoundEdit::Duplicate => RowEdit::DuplicateSound(now.sounds.id(row.sound.variant)),
        SoundEdit::AddPreset(preset) => RowEdit::AddPreset(preset),
        SoundEdit::Remove(place) => RowEdit::RemoveSound(now.sounds.id(place)),
    });
    let change = changed.as_ref().map(|now| RowEdit::EditInstrument {
        before: Arc::clone(made),
        now: Arc::clone(now),
    });
    let mut output = MakerOutput {
        edits: change.into_iter().chain(sound_edit).collect(),
        request: None,
        listen: false,
    };
    ui.horizontal_wrapped(|ui| {
        let draft = panel.draft;
        let sound = (draft, row.sound.source(&row.instrument));
        output.listen = listen_button(ui, &scope, sound, audible);
        output.request = shelf_footer(ui, &scope, draft, now, choices.shelf, &taken)
            .filter(|_| !panel.loaded)
            .map(|choice| Request::Shelf(row.id, Arc::clone(now), choice));
        // The button that was pressed is another one now.
        if output.request.is_some() {
            match chosen {
                Some(_) => pass_to_chosen_sound(ui.ctx(), id),
                None => pass_to_handle(ui.ctx(), row.id),
            }
        }
        // Undo can add or remove a Save as button just before Done.
        let done = ui
            .scope_builder(
                egui::UiBuilder::new().scope_id(syzygy::focus::editor_id(ui, id.with("done"))),
                |ui| ui.button("Done"),
            )
            .inner
            .accessible_name(format!("{scope} done with the instrument"));
        if closes_panel(&done) {
            Section::Instrument.set_open(ui.ctx(), row.id, false);
            pass_to_handle(ui.ctx(), row.id);
        }
    });
    output
}

/// Whether `button`, which closes the panel, was pressed and may do so: not while
/// the mouse holds a knob, whose change would never arrive.
pub(super) fn closes_panel(button: &egui::Response) -> bool {
    button.clicked() && button.ctx.dragged_id().is_none()
}
