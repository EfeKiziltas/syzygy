//! The volume and equalizer sliders, the same for the master and for a track.

use eframe::egui::{self, Color32, RichText, Theme};

use syzygy::widgets::style_sliders;
use syzygy_document::model::{EqChoice, StripChoice};

/// Which controls of a channel strip [`channel_strip`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StripPart {
    /// Just the volume slider.
    Volume,
    /// The three equalizer sliders and the reset button.
    Equalizer,
    /// Both, one after the other.
    Both,
}

/// Draws the controls of one channel strip, for the master and for every track alike.
///
/// The sliders edit `strip` directly; their ranges keep it valid. `scope` says
/// whose strip it is ("Master", "Track 3") and names the controls for screen
/// readers. `accent` colours the filled part of the sliders; `None` keeps the
/// theme's colour. Volume is in percent and the bands in whole decibels.
pub(super) fn channel_strip(
    ui: &mut egui::Ui,
    theme: Theme,
    strip: &mut StripChoice,
    scope: &str,
    accent: Option<Color32>,
    part: StripPart,
) {
    style_sliders(ui, theme, accent);
    if part != StripPart::Equalizer {
        ui.add(
            egui::Slider::new(&mut strip.volume, StripChoice::VOLUME_RANGE)
                .suffix("%")
                .update_while_editing(false)
                .trailing_fill(true)
                .handle_shape(egui::style::HandleShape::Circle),
        )
        .on_hover_text("Volume")
        .accessible_name(format!("{scope} volume"));
    }
    if part != StripPart::Volume {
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
}
