//! The volume and equalizer sliders, the same for the master and for a track.

use eframe::egui::{self, Color32, RichText, Theme};

use syzygy::widgets::style_sliders;
use syzygy_document::model::{EqChoice, StripChoice};
use syzygy_document::volume::Volume;

/// A volume, in percent. `name` is for screen readers.
pub(super) fn volume_slider(ui: &mut egui::Ui, volume: &mut Volume, name: &str) {
    let mut percent = volume.percent();
    let slider = egui::Slider::new(&mut percent, Volume::RANGE)
        .suffix("%")
        .update_while_editing(false)
        .trailing_fill(true)
        .handle_shape(egui::style::HandleShape::Circle);
    ui.add(slider).on_hover_text("Volume").accessible_name(name);
    *volume = Volume::clamped(percent);
}

/// The same volume control for the master and each track. `scope` names
/// the channel for screen readers.
pub(super) fn channel_volume(
    ui: &mut egui::Ui,
    theme: Theme,
    volume: &mut Volume,
    scope: &str,
    accent: Option<Color32>,
) {
    style_sliders(ui, theme, accent);
    volume_slider(ui, volume, &format!("{scope} volume"));
}

/// The three bands in whole decibels and their shared reset button.
pub(super) fn equalizer(
    ui: &mut egui::Ui,
    theme: Theme,
    strip: &mut StripChoice,
    scope: &str,
    accent: Option<Color32>,
) {
    style_sliders(ui, theme, accent);
    for (label, name, value) in [
        ("Low", "low", &mut strip.eq.low),
        ("Mid", "mid", &mut strip.eq.mid),
        ("High", "high", &mut strip.eq.high),
    ] {
        ui.label(RichText::new(label).weak());
        ui.add(
            egui::Slider::new(value, EqChoice::RANGE)
                .suffix(" dB")
                .update_while_editing(false)
                .integer()
                .handle_shape(egui::style::HandleShape::Circle),
        )
        .accessible_name(format!("{scope} equalizer {name}"));
    }
    let clear = ui
        .add_enabled(!strip.eq.is_flat(), egui::Button::new("Reset"))
        .accessible_name(format!("Reset {} equalizer", scope.to_lowercase()));
    if clear.clicked() {
        strip.reset_eq();
    }
}
