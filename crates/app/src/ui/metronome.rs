//! The controls of the metronome: a switch, and what can be set while it is on.

use eframe::egui::{self, ComboBox, DragValue, RichText, Theme};
use syzygy_audio::{ClickSound, CountIn};
use syzygy_engine::BeatsPerBar;

use super::strip::volume_slider;
use syzygy::widgets::{drop_down, style_sliders};
use syzygy_document::metronome::MetronomeChoice;

/// The switch. What can be set is drawn by [`metronome_settings`], on a line of its own.
pub(super) fn metronome_switch(ui: &mut egui::Ui, choice: &mut MetronomeChoice) {
    ui.checkbox(&mut choice.on, "Metronome")
        .on_hover_text("Clicks on every beat, and counts in before the pattern starts");
}

/// What can be set, on a line that wraps.
pub(super) fn metronome_settings(ui: &mut egui::Ui, theme: Theme, choice: &mut MetronomeChoice) {
    ui.horizontal_wrapped(|ui| {
        style_sliders(ui, theme, None);
        ui.label(RichText::new("Sound").weak());
        pick(
            ui,
            "Metronome sound",
            &mut choice.sound,
            &ClickSound::ALL,
            ClickSound::name,
        );
        volume_slider(ui, &mut choice.volume, "Metronome volume");
        ui.label(RichText::new("Beats in a bar").weak());
        let mut beats = choice.beats_per_bar.get();
        ui.add(
            DragValue::new(&mut beats)
                .range(BeatsPerBar::RANGE)
                .speed(0.1)
                .update_while_editing(false),
        )
        .on_hover_text("The first beat of a bar has a higher click")
        .accessible_name("Metronome beats in a bar");
        choice.beats_per_bar = BeatsPerBar::new(beats).unwrap_or(choice.beats_per_bar);
        ui.label(RichText::new("Count-in").weak());
        pick(
            ui,
            "Metronome count-in",
            &mut choice.count_in,
            &CountIn::ALL,
            CountIn::name,
        );
    });
}

/// A drop-down list, which screen readers call `name`, of `all` there is to choose from.
fn pick<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    name: &str,
    chosen: &mut T,
    all: &[T],
    label: fn(T) -> &'static str,
) {
    let list = ComboBox::from_id_salt(name).selected_text(label(*chosen));
    let picked = drop_down(ui, list, name, |ui| {
        let mut picked = None;
        for &one in all {
            if ui.selectable_label(*chosen == one, label(one)).clicked() {
                picked = Some(one);
            }
        }
        picked
    });
    *chosen = picked.inner.unwrap_or(*chosen);
}
