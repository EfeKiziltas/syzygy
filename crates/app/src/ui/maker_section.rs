//! The section of a track that its instrument is changed in.

use std::sync::Arc;

use eframe::egui::{self, RichText};

use super::pickers::Choices;
use super::{Request, Section, track_name};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{InstrumentName, MadeInstrument};
use syzygy::maker::instrument_maker;
use syzygy::model::{SoundChoice, TrackRow};

/// What the user did in the section of a made instrument.
pub(super) struct MakerOutput {
    /// The instrument is like this now.
    pub(super) edit: Option<MadeInstrument>,
    /// The app has to do something.
    pub(super) request: Option<Request>,
}

/// The section of a row that its instrument is changed in, below the controls.
pub(super) fn maker_section(
    ui: &mut egui::Ui,
    index: usize,
    row: &TrackRow,
    made: &Arc<MadeInstrument>,
    choices: &Choices<'_>,
) -> MakerOutput {
    let scope = track_name(index);
    let id = Section::Instrument.id(row.id).with("draft");
    let taken = |name: &str| {
        let mut others = choices.pattern.iter().filter(|other| *other != made);
        others.any(|other| other.name.as_str() == name)
    };
    let mut output = MakerOutput {
        edit: instrument_maker(ui, id, &scope, made, &taken),
        request: None,
    };
    // What the buttons keep is the instrument as it is now: the click on one of
    // them may be what ended the last change.
    let now = output.edit.clone().map(Arc::new);
    let now = now.as_ref().unwrap_or(made);
    if matches!(row.sound, SoundChoice::Custom(_)) {
        let note = "This track plays a WAV file. Choose “As made” as its sound to hear these.";
        ui.label(RichText::new(note).weak());
    }
    ui.horizontal_wrapped(|ui| {
        output.request = shelf_buttons(ui, index, now, choices.shelf, &taken);
        if ui
            .button("Done")
            .accessible_name(format!("{scope} done with the instrument"))
            .clicked()
        {
            Section::Instrument.set_open(ui.ctx(), row.id, false);
        }
    });
    output
}

/// Why the buttons for the user's own list cannot be pressed.
const NO_LIST: &str =
    "The list of your instruments cannot be read or written, so nothing can be kept in it";

/// The buttons that put the instrument on the user's own list or take it off.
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
    let button = |ui: &mut egui::Ui, label: &str, help: &str| {
        ui.add_enabled(shelf.can_keep(), egui::Button::new(label))
            .on_hover_text(help)
            .on_disabled_hover_text(NO_LIST)
            .accessible_name(format!("{scope} {}", label.to_lowercase()))
            .clicked()
    };
    match shelf.namesake(made) {
        None => {
            if button(ui, "Add to my instruments", "Use it in other patterns too") {
                request = Some(Request::Keep(Arc::clone(made)));
            }
        }
        Some(kept) if kept == made => {
            let help = "Patterns that use it keep it";
            if button(ui, "Remove from my instruments", help) {
                request = Some(Request::Forget(Arc::clone(made)));
            }
        }
        Some(_) => {
            let name = &made.name;
            let help = format!(
                "My instruments has another {name}. This one takes its place, and Undo does not bring that one back"
            );
            if button(ui, &format!("Replace {name} in my instruments"), &help) {
                request = Some(Request::Keep(Arc::clone(made)));
            }
            let free = InstrumentName::free(name.as_str(), |name| shelf.has(name) || taken(name));
            let help = format!("Keeps both. This one is called {free} from now on");
            if button(ui, &format!("Add as {free}"), &help) {
                let renamed = MadeInstrument {
                    name: free,
                    ..(**made).clone()
                };
                request = Some(Request::KeepAs(index, renamed));
            }
        }
    }
    request
}
