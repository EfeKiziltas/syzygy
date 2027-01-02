//! The cards above the tracks: transport, files and the master strip.

use eframe::egui::{self, RichText, Theme};
use syzygy_engine::Tempo;

use super::glass_card;
use super::metronome::{metronome_settings, metronome_switch};
use super::notices::notice_chips;
use super::strip::{equalizer, volume_slider};
use crate::audio_link::OutputInfo;
use crate::menu::{Export, MenuAction};
use std::sync::Arc;
use std::time::Duration;
use syzygy::notice::{Notices, Topic};
use syzygy::theme;
use syzygy::transport::Command;
use syzygy::widgets::{action_button, play_button, style_sliders, whole_number};
use syzygy_document::metronome::MetronomeChoice;
use syzygy_document::model::{BPM_RANGE, StripChoice};

/// The master card puts everything on one line when it is at least this wide.
const WIDE_MASTER_CARD: f32 = 910.0;

/// The current set of export buttons.
#[derive(Debug, Clone, Copy)]
pub struct Exports {
    /// A click from before the last export cannot start a second one.
    pub revision: u64,
    /// A file is being written.
    pub busy: bool,
    /// Only the overview needs a drawing.
    pub overview_shown: bool,
}

/// Keep the transport compact. The label's description also reaches screen readers.
#[derive(Debug)]
pub struct OutputText {
    shown: OutputInfo,
    label: Arc<RichText>,
    help: Arc<RichText>,
}

impl OutputText {
    /// Only the latest reading is useful. Ignore jitter below the displayed
    /// precision here, leaving the audible clocks at their full precision.
    pub fn refresh(saved: &mut Option<Self>, reading: Option<OutputInfo>) {
        let Some(mut info) = reading else {
            *saved = None;
            return;
        };
        info.latency = info.latency.map(tenth_ms);
        info.buffer = info.buffer.map(tenth_ms);
        if saved.as_ref().is_some_and(|text| text.shown == info) {
            return;
        }

        let OutputInfo {
            latency,
            buffer,
            sample_rate,
            overruns,
        } = info;
        let label = || {
            let text = syzygy_document::model::latency_text(latency)
                .unwrap_or_else(|| "Audio output".into());
            Arc::new(RichText::new(text).small().weak())
        };
        let help = || {
            let length = buffer.map_or_else(
                || "unknown".into(),
                |duration| format!("{:.1} ms", duration.as_secs_f64() * 1000.0),
            );
            Arc::new(RichText::new(format!(
                "Sample rate {sample_rate} Hz\nBuffer {length}\nOverruns since opening this output: {overruns}\nAn overrun can cause a click or gap."
            )))
        };
        if let Some(text) = saved {
            if text.shown.latency != latency {
                text.label = label();
            }
            if text.shown.buffer != buffer
                || text.shown.sample_rate != sample_rate
                || text.shown.overruns != overruns
            {
                text.help = help();
            }
            text.shown = info;
        } else {
            *saved = Some(Self {
                shown: info,
                label: label(),
                help: help(),
            });
        }
    }
}

fn tenth_ms(time: Duration) -> Duration {
    let tenths = (time.subsec_micros() + 50) / 100;
    Duration::from_secs(time.as_secs())
        .saturating_add(Duration::from_micros(u64::from(tenths) * 100))
}

/// What the top bar shows besides the controls.
#[derive(Debug, Clone, Copy)]
pub struct TopBarInfo<'a> {
    /// Identity of the open pattern, stable across ordinary edits.
    pub pattern_revision: u64,
    /// Play can be cancelled even before there is a position to show.
    pub command: Command,
    /// Where playback is, in words; `None` while it is stopped.
    pub place: Option<&'a str>,
    /// How the pattern lines up again, in words.
    pub realignment: &'a str,
    /// A link to the score when limb checks need attention.
    pub limbs: Option<&'a str>,
    /// Device details while a working output is connected.
    pub output: Option<&'a OutputText>,
    /// What there is to tell the user.
    pub notices: &'a Notices,
    /// Which of the export buttons can be pressed.
    pub exports: Exports,
    /// There is a change to undo.
    pub can_undo: bool,
    /// There is an undone change to redo.
    pub can_redo: bool,
}

/// What the user did in the top bar during one frame.
#[derive(Debug, Default)]
pub struct TopBarOutput {
    /// The Play/Stop button was clicked.
    pub play_clicked: bool,
    /// A file button was clicked.
    pub file_action: Option<MenuAction>,
    /// The notice about this was dismissed.
    pub dismissed: Option<Topic>,
}

/// Draws the top bar and reports what was clicked.
///
/// `info` is everything it shows besides what it changes.
pub fn top_bar(
    ui: &mut egui::Ui,
    bpm: &mut Tempo,
    swing: &mut syzygy_engine::Swing,
    master: &mut StripChoice,
    metronome: &mut MetronomeChoice,
    info: TopBarInfo<'_>,
) -> TopBarOutput {
    let theme = theme::theme_of(ui);
    let visible = ui.clip_rect().intersect(ui.available_rect_before_wrap());
    egui::Panel::top(("top_bar", ui.is_enabled()))
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 8,
            bottom: 8,
        }))
        .show(ui, |ui| {
            // The panel clips to its previous height. Its contents can wrap
            // on resize, and a stopped window may get no second frame.
            ui.set_clip_rect(visible);
            ui.spacing_mut().item_spacing.y = theme::GRID;
            let (play_clicked, file_action) =
                transport_card(ui, theme, bpm, swing, metronome, info);
            ui.push_id(("master strip", info.pattern_revision), |ui| {
                master_card(ui, theme, master);
            });
            let dismissed = notice_chips(ui, theme, info.notices);
            // Room below the last card for its shadow, which the panel would clip.
            ui.add_space(theme::GRID);
            TopBarOutput {
                play_clicked,
                file_action,
                dismissed,
            }
        })
        .inner
}

/// The first card: Play, tempo, metronome, the beat readout and how long the
/// pattern takes to realign on the first row, and the file buttons on a row of their
/// own. What the metronome is set to comes between them while it is on.
///
/// The first row wraps, so a long text moves down instead of running over
/// anything at any window width.
fn transport_card(
    ui: &mut egui::Ui,
    theme: Theme,
    bpm: &mut Tempo,
    swing: &mut syzygy_engine::Swing,
    metronome: &mut MetronomeChoice,
    info: TopBarInfo<'_>,
) -> (bool, Option<MenuAction>) {
    glass_card(ui, theme, |ui| {
        let play_clicked = ui
            .horizontal_wrapped(|ui| {
                let clicked = ui
                    .push_id(("transport", info.pattern_revision), |ui| {
                        play_button(ui, theme, info.command)
                    })
                    .inner;
                ui.label(RichText::new("BPM").weak());
                ui.push_id(("tempo", info.pattern_revision), |ui| {
                    tempo_control(ui, bpm).accessible_name("Tempo in beats per minute");
                });
                super::swing::pattern_swing(ui, swing, info.pattern_revision);
                metronome_switch(ui, metronome);
                if let Some(place) = info.place {
                    ui.label(RichText::new(place).strong());
                } else {
                    // Keep the link's focus and queued clicks when the first beat arrives.
                    ui.skip_ahead_auto_ids(1);
                }
                super::overview::realignment_link(ui, info.realignment);
                if let Some(label) = info.limbs {
                    super::overview::limb_link(ui, label);
                }
                if let Some(output) = info.output {
                    ui.add(egui::Label::new(output.label.clone()).extend())
                        .on_hover_text(output.help.clone());
                }
                clicked
            })
            .inner;
        if metronome.on {
            metronome_settings(ui, theme, metronome);
        }
        // The metronome settings can appear between a press and its release.
        let files = ui.scope_id().with(("files", info.pattern_revision));
        let file_action = ui
            .scope_builder(egui::UiBuilder::new().scope_id(files), |ui| {
                ui.horizontal(|ui| file_buttons(ui, info)).inner
            })
            .inner;
        (play_clicked, file_action)
    })
}

/// A tempo control, kept in the engine's range.
pub(super) fn tempo_control(ui: &mut egui::Ui, tempo: &mut Tempo) -> egui::Response {
    let mut bpm = tempo.bpm();
    let response = whole_number(ui, &mut bpm, BPM_RANGE);
    *tempo = Tempo::clamped(bpm);
    response
}

/// The file buttons, in reading order, then Undo and Redo. The exports wait
/// while one is running, and Undo and Redo while there is nothing to do.
fn file_buttons(ui: &mut egui::Ui, info: TopBarInfo<'_>) -> Option<MenuAction> {
    let files = [
        ("Open…", MenuAction::Open, true),
        ("Save", MenuAction::Save, true),
        ("Save as…", MenuAction::SaveAs, true),
    ];
    let exports = Export::ALL.map(|format| {
        let available = match format {
            Export::Midi | Export::Wav => true,
            Export::Overview => info.exports.overview_shown,
        };
        (
            format.label(),
            MenuAction::Export(format),
            available && !info.exports.busy,
        )
    });
    let history = [
        ("Undo", MenuAction::Undo, info.can_undo),
        ("Redo", MenuAction::Redo, info.can_redo),
    ];
    let mut action = None;
    let mut draw = |ui: &mut egui::Ui, buttons: &[(&str, MenuAction, bool)]| {
        for &(label, file_action, enabled) in buttons {
            if action_button(ui, label, enabled).clicked() {
                action = Some(file_action);
            }
        }
    };
    draw(ui, &files);
    ui.push_id(("exports", info.exports.revision), |ui| draw(ui, &exports));
    draw(ui, &history);
    action
}

/// The master card: the master volume and equalizer, drawn like a track's.
///
/// On a narrow window the volume and the equalizer take a line each.
fn master_card(ui: &mut egui::Ui, theme: Theme, master: &mut StripChoice) {
    // Keep queued adjustments on this document's EQ when it wraps to a new line.
    let eq_id = ui.scope_id().with("Master EQ");
    let eq = |ui: &mut egui::Ui, master: &mut StripChoice| {
        ui.scope_builder(egui::UiBuilder::new().scope_id(eq_id), |ui| {
            equalizer(ui, master, "Master");
        });
    };
    glass_card(ui, theme, |ui| {
        style_sliders(ui, theme, None);
        let wide = ui.available_width() >= WIDE_MASTER_CARD;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Master").strong());
            volume_slider(ui, &mut master.volume, "Master volume");
            if wide {
                eq(ui, master);
            }
        });
        if !wide {
            ui.horizontal(|ui| eq(ui, master));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_change_the_drummer_can_see_rebuilds_the_output_text()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut info = OutputInfo {
            latency: Some(Duration::from_micros(5311)),
            buffer: Some(Duration::from_micros(5349)),
            sample_rate: 48_000,
            overruns: 0,
        };
        let mut saved = None;
        OutputText::refresh(&mut saved, Some(info));
        info.latency = Some(Duration::from_micros(5349));
        info.buffer = Some(Duration::from_micros(5300));
        let used = allocation_counter::measure(|| OutputText::refresh(&mut saved, Some(info)));
        assert_eq!((used.count_total, used.count_current), (0, 0));
        let mut update = |reading| -> Result<_, Box<dyn std::error::Error>> {
            OutputText::refresh(&mut saved, Some(reading));
            let text = saved.as_ref().ok_or("missing output")?;
            Ok((text.label.clone(), text.help.clone()))
        };
        let (_, previous_help) = update(info)?;
        info.latency = Some(Duration::from_micros(5350));
        let (label, help) = update(info)?;
        assert_eq!(label.text(), "Output latency 5.4 ms");
        assert!(Arc::ptr_eq(&previous_help, &help));
        info.buffer = None;
        assert!(update(info)?.1.text().contains("Buffer unknown"));
        info.overruns = 1;
        let (same, help) = update(info)?;
        assert!(help.text().contains("output: 1"));
        assert!(Arc::ptr_eq(&same, &label));
        info.sample_rate = 96_000;
        assert!(update(info)?.1.text().contains("96000 Hz"));
        OutputText::refresh(&mut saved, None);
        assert!(saved.is_none());
        Ok(())
    }
}
