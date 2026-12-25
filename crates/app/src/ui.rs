//! Drawing code: the top bar, the track rows and the step grid.
//!
//! These functions only draw and report what the user did. Changes to the
//! cells go through [`Model`](syzygy::model::Model) methods, which keeps the rules in one place.

mod handle;
mod maker_section;
mod notices;
mod overview;
mod pickers;
mod row;
mod row_edit;
mod row_tools;
mod section;
mod steps;
mod strip;
mod top_bar;
mod tracks;

use eframe::egui::{self, Theme};

use syzygy::theme;

pub use handle::focus_handle;
pub use section::Section;
pub use top_bar::{Exports, TopBarInfo, TopBarOutput, top_bar};
pub use tracks::{Request, TrackListOutput, track_list};

/// What screen readers and tests call the track at this place in the list.
fn track_name(index: usize) -> String {
    format!("Track {}", index + 1)
}

/// What they call one of its controls.
fn control_name(index: usize, control: &str) -> String {
    format!("{} {control}", track_name(index))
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
