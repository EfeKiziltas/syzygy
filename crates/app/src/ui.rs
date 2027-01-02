//! Drawing code: the top bar, the track rows and the step grid.
//!
//! What the user changes takes one of three ways:
//!
//! - A value that no other one depends on, such as a volume, mute or the step
//!   duration, is written to its row or to the model as its control is drawn.
//! - What has a rule to keep, between the parts of a row or between rows, is a
//!   `RowEdit`. It goes to a method of [`Model`] once every
//!   row is drawn, which keeps the rules in one place.
//! - What is about files, the user's own instruments or a notice is a [`Request`],
//!   which the app answers after the frame's edits.
//!
//! Nobody has to be told of a change. The app compares the model with what it was,
//! and that is how Undo, the title, the audio thread and the recovery copy know.

mod handle;
mod maker_section;
mod metronome;
mod notices;
mod overview;
mod pickers;
mod row;
mod row_edit;
mod row_tools;
mod section;
mod steps;
mod strip;
mod swing;
mod top_bar;
mod tracks;

use eframe::egui::{self, Theme};

use syzygy::theme;
use syzygy_audio::MAX_TRACKS;
use syzygy_document::model::Model;

pub use handle::pass_to_handle;
pub use section::Section;
pub use top_bar::{Exports, OutputText, TopBarInfo, TopBarOutput, top_bar};
pub use tracks::{Request, SoundTarget, TrackListOutput, track_list};

/// The cards need the mix before editing. Read it again afterwards so
/// the overview sees this frame’s edits without scanning for solos per mark.
fn audible_tracks(model: &Model) -> [bool; MAX_TRACKS] {
    let mut heard = model.audibility();
    std::array::from_fn(|_| heard.next().unwrap_or(false))
}

/// What screen readers and tests call the track at this place in the list.
fn track_name(index: usize) -> String {
    format!("Track {}", index + 1)
}

/// What they call one of its controls.
fn control_name(index: usize, control: &str) -> String {
    format!("Track {} {control}", index + 1)
}

/// Draws `card` as a glass card and puts the lit top edge on it.
fn glass_card<R>(
    ui: &mut egui::Ui,
    theme: Theme,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let card = theme::glass_frame(theme).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add_contents(ui)
    });
    let outer = card
        .response
        .rect
        .shrink2(egui::vec2(f32::from(theme::SIDE_MARGIN), 0.0));
    theme::paint_card_highlight(ui.painter(), theme, outer);
    card.inner
}

#[cfg(test)]
mod handle_tests;
