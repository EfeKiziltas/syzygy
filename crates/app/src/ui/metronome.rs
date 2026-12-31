//! The controls of the metronome: a switch, and what can be set while it is on.

use eframe::egui::{self, Checkbox, ComboBox, RichText, Theme};
use syzygy_audio::{ClickSound, CountIn};
use syzygy_engine::BeatsPerBar;

use super::strip::volume_slider;
use syzygy::widgets::{drop_down, style_sliders, whole_number};
use syzygy_document::metronome::MetronomeChoice;

/// The switch. What can be set is drawn by [`metronome_settings`], on a line of its own.
pub(super) fn metronome_switch(ui: &mut egui::Ui, choice: &mut MetronomeChoice) {
    ui.checkbox(&mut choice.on, "Metronome")
        .on_hover_text("Set a count-in, a click while playing, or both");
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
        whole_number(ui, &mut beats, BeatsPerBar::RANGE)
            .on_hover_text("Beats are quarter notes. The first one of a bar has a higher click")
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
        let mut clicks = choice.clicks_while_playing();
        let switch = Checkbox::new(&mut clicks, "Click while playing");
        let enabled = ui.is_enabled() && !choice.has_to_click();
        let switch = ui
            .push_id(("click while playing", enabled), |ui| {
                ui.add_enabled(enabled, switch)
            })
            .inner
            .on_hover_text("Untick it to hear only the count-in")
            .on_disabled_hover_text("Without a count-in it always clicks while playing");
        if switch.changed() {
            choice.while_playing = clicks;
        }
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
