//! The section of a track that its instrument is changed in.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use super::handle::grip_id;
use super::pickers::Choices;
use super::tracks::RowEdit;
use super::{Request, Section, track_name};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{MadeInstrument, Name};
use syzygy::maker::{SoundEdit, focus_chosen_sound, instrument_maker};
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
        output.request = shelf_buttons(ui, index, now, choices.shelf, &taken);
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

/// Why a track cannot be listened to.
const SILENT: &str = "This track is silent: it is muted, or another one plays solo";

/// The button that has the track heard once. Returns whether it was clicked.
fn listen_button(ui: &mut egui::Ui, scope: &str, audible: bool) -> bool {
    ui.add_enabled(audible, egui::Button::new("Listen"))
        .on_disabled_hover_text(SILENT)
        .accessible_name(format!("{scope} listen"))
        .clicked()
}

/// Puts the keyboard on the handle of a track.
fn focus_handle(ui: &egui::Ui, row: &TrackRow) {
    let handle = grip_id(row.id);
    ui.memory_mut(|memory| memory.request_focus(handle));
}

/// Why the buttons for the user's own list cannot be pressed.
const NO_LIST: &str =
    "The list of your instruments cannot be read or written, so nothing can be kept in it";

/// Where the instrument stands with the user's own list, and the buttons that
/// put it there or take it off.
///
/// The list may have another one of the same name: an earlier state of this one,
/// or one that has nothing to do with it, as in a pattern that a friend made.
/// There is no Undo for the list, so the buttons say what happens to that one.
fn shelf_buttons(
    ui: &mut egui::Ui,
    index: usize,
    made: &Arc<MadeInstrument>,
    shelf: &Shelf,
    taken: &dyn Fn(&str) -> bool,
) -> Option<Request> {
    let scope = track_name(index);
    let mut request = None;
    // `said` is the name for screen readers, which has no line of status before it.
    let button = |ui: &mut egui::Ui, label: &str, said: &str, help: &str| {
        // Named for what it does: a click that began on one of these buttons must
        // not end on another that took its place.
        let button = ui.push_id(label, |ui| {
            ui.add_enabled(shelf.can_keep(), egui::Button::new(label))
        });
        button
            .inner
            .on_hover_text(help)
            .on_disabled_hover_text(NO_LIST)
            .accessible_name(format!("{scope} {}", said.to_lowercase()))
            .clicked()
    };
    let status = |ui: &mut egui::Ui, text: String| ui.label(RichText::new(text).weak());
    match shelf.namesake(made) {
        None => {
            status(ui, "Only in this pattern so far".to_owned());
            let label = "Save to my instruments";
            let help = "Use it in other patterns too. This pattern has it either way";
            if button(ui, label, label, help) {
                request = Some(Request::Keep(index));
            }
        }
        Some(kept) if kept == made => {
            status(ui, "In my instruments".to_owned());
            let label = "Remove from my instruments";
            if button(ui, label, label, "Patterns that use it keep it") {
                request = Some(Request::Forget(Arc::clone(made)));
            }
        }
        Some(_) => {
            let name = &made.name;
            status(ui, format!("My instruments has a different {name}"));
            let help = format!(
                "My instruments has another {name}. This one takes its place, and Undo does not bring that one back"
            );
            let said = format!("Replace {name} in my instruments");
            if button(ui, "Replace it", &said, &help) {
                request = Some(Request::Keep(index));
            }
            let free = Name::free(name.as_str(), |name| shelf.has(name) || taken(name));
            let help = format!("Keeps both. This one is called {free} from now on");
            let label = format!("Save as {free}");
            if button(ui, &label, &label, &help) {
                request = Some(Request::KeepAs(index, free));
            }
        }
    }
    request
}
