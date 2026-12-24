//! The cards above the tracks: transport, files and the master strip.

use eframe::egui::{
    self, Align2, DragValue, FontId, Pos2, Rect, RichText, Role, Sense, Shape, Stroke, StrokeKind,
    Theme, WidgetInfo,
};
use syzygy_engine::Tempo;

use super::glass_card;
use super::strip::{StripPart, channel_strip};
use crate::menu::MenuAction;
use syzygy::model::{BPM_RANGE, StripChoice};
use syzygy::theme;

/// The master card puts everything on one line when it is at least this wide.
const WIDE_MASTER_CARD: f32 = 910.0;

/// The result of the last file action, shown next to the file buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// What happened, in a sentence.
    pub text: String,
    /// Whether it failed, which draws the text in the warning colour.
    pub is_error: bool,
}

/// Which of the export buttons can be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exports {
    /// A file is being exported, so none of them can.
    Busy,
    /// MIDI and WAV can. The overview can only while it is shown.
    Ready {
        /// The overview is shown.
        overview_shown: bool,
    },
}

/// What the top bar shows besides the controls.
#[derive(Debug, Clone, Copy)]
pub struct TopBarInfo<'a> {
    /// How the pattern lines up again, in words.
    pub realignment: &'a str,
    /// The output latency, in words, once known.
    pub latency: Option<&'a str>,
    /// A sentence about a problem with the sound, drawn as a warning chip.
    pub audio_notice: Option<&'a str>,
    /// The result of the last file action.
    pub status: Option<&'a Status>,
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
}

/// Draws the top bar and reports what was clicked.
///
/// `beat` is the playback position while playing, `None` otherwise. `info`
/// is everything else it shows.
pub fn top_bar(
    ui: &mut egui::Ui,
    bpm: &mut Tempo,
    master: &mut StripChoice,
    beat: Option<f64>,
    info: TopBarInfo<'_>,
) -> TopBarOutput {
    let theme = theme::theme_of(ui);
    egui::Panel::top("top_bar")
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            left: 0,
            right: 0,
            top: 8,
            bottom: 8,
        }))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = theme::GRID;
            let (play_clicked, file_action) = transport_card(ui, theme, bpm, beat, info);
            master_card(ui, theme, master);
            if let Some(notice) = info.audio_notice {
                chip(ui, theme, true, notice);
            }
            if let Some(status) = info.status {
                chip(ui, theme, status.is_error, &status.text);
            }
            // Room below the last card for its shadow, which the panel would clip.
            ui.add_space(theme::GRID);
            TopBarOutput {
                play_clicked,
                file_action,
            }
        })
        .inner
}

/// A glass chip with one line of text; `warn` gives it the warm warning tint.
///
/// A text too long for the line is cut off with "…" rather than wrapped, so it
/// cannot push the rest of the window down. The whole text shows on hover.
fn chip(ui: &mut egui::Ui, theme: Theme, warn: bool, text: &str) {
    let colours = theme::palette(theme);
    theme::chip_frame(theme, warn).show(ui, |ui| {
        let mut shown = RichText::new(text);
        if warn {
            shown = shown.color(colours.warn);
        }
        ui.add(egui::Label::new(shown).truncate());
    });
}

/// The first card: Play, tempo, the beat readout and how long the pattern takes
/// to realign on the first row, and the file buttons on a row of their own.
///
/// The first row wraps, so a long text moves down instead of running over
/// anything at any window width.
fn transport_card(
    ui: &mut egui::Ui,
    theme: Theme,
    bpm: &mut Tempo,
    beat: Option<f64>,
    info: TopBarInfo<'_>,
) -> (bool, Option<MenuAction>) {
    glass_card(ui, theme, |ui| {
        let play_clicked = ui
            .horizontal_wrapped(|ui| {
                let clicked = play_button(ui, theme, beat.is_some());
                ui.label(RichText::new("BPM").weak());
                tempo_control(ui, bpm).accessible_name("Tempo in beats per minute");
                if let Some(position) = beat {
                    // Musicians count from beat 1. Whole beats only: a readout that
                    // changed every tenth would force ten redraws per beat.
                    ui.label(RichText::new(format!("Beat {:.0}", position.floor() + 1.0)).strong());
                }
                ui.label(RichText::new(info.realignment).small().weak());
                if let Some(latency) = info.latency {
                    ui.label(RichText::new(latency).small().weak());
                }
                clicked
            })
            .inner;
        let file_action = ui.horizontal(|ui| file_buttons(ui, info)).inner;
        (play_clicked, file_action)
    })
}

/// A tempo control: a number that can be dragged or typed, kept in the engine's range.
pub(super) fn tempo_control(ui: &mut egui::Ui, tempo: &mut Tempo) -> egui::Response {
    let mut bpm = tempo.bpm();
    let response = ui.add(DragValue::new(&mut bpm).range(BPM_RANGE).speed(0.5));
    *tempo = Tempo::clamped(bpm);
    response
}

/// The file buttons, in reading order, then Undo and Redo. The exports wait
/// while one is running, and Undo and Redo while there is nothing to do.
fn file_buttons(ui: &mut egui::Ui, info: TopBarInfo<'_>) -> Option<MenuAction> {
    let idle = !matches!(info.exports, Exports::Busy);
    let overview = matches!(
        info.exports,
        Exports::Ready {
            overview_shown: true
        }
    );
    let buttons = [
        ("Open…", MenuAction::Open, true),
        ("Save", MenuAction::Save, true),
        ("Save as…", MenuAction::SaveAs, true),
        ("Export MIDI…", MenuAction::ExportMidi, idle),
        ("Export WAV…", MenuAction::ExportWav, idle),
        ("Export overview…", MenuAction::ExportOverview, overview),
        ("Undo", MenuAction::Undo, info.can_undo),
        ("Redo", MenuAction::Redo, info.can_redo),
    ];
    let mut action = None;
    for (label, file_action, enabled) in buttons {
        if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
            action = Some(file_action);
        }
    }
    action
}

/// The big Play/Stop pill with its glyph. Returns whether it was clicked.
///
/// The glyph is drawn as a shape, not text, so it never depends on a font.
fn play_button(ui: &mut egui::Ui, theme: Theme, playing: bool) -> bool {
    let label = if playing { "Stop" } else { "Play" };
    let (rect, response) = ui.allocate_exact_size(theme::PLAY_SIZE, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let painter = ui.painter();
    let radius = rect.height() / 2.0;
    let fill = theme::play_fill(theme, playing, response.hovered());
    let glow = egui::epaint::Shadow {
        offset: [0, 3],
        blur: 10,
        spread: 0,
        color: fill.gamma_multiply(0.45),
    };
    painter.add(glow.as_shape(rect, radius));
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, egui::Color32::from_white_alpha(70)),
        StrokeKind::Inside,
    );
    let ink = egui::Color32::WHITE;
    let glyph_centre = Pos2::new(rect.left() + 28.0, rect.center().y);
    if playing {
        let square = Rect::from_center_size(glyph_centre, egui::vec2(12.0, 12.0));
        painter.rect_filled(square, 3.0, ink);
    } else {
        let (half_height, left, right) = (7.0, -4.0, 6.0);
        painter.add(Shape::convex_polygon(
            vec![
                glyph_centre + egui::vec2(left, -half_height),
                glyph_centre + egui::vec2(right, 0.0),
                glyph_centre + egui::vec2(left, half_height),
            ],
            ink,
            Stroke::NONE,
        ));
    }
    painter.text(
        Pos2::new(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(16.0),
        ink,
    );
    response.clicked()
}

/// The master card: the master volume and equalizer, drawn like a track's.
///
/// On a narrow window the volume and the equalizer take a line each.
fn master_card(ui: &mut egui::Ui, theme: Theme, master: &mut StripChoice) {
    glass_card(ui, theme, |ui| {
        if ui.available_width() >= WIDE_MASTER_CARD {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Master").strong());
                channel_strip(ui, theme, master, "Master", None, StripPart::Both);
            });
        } else {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Master").strong());
                channel_strip(ui, theme, master, "Master", None, StripPart::Volume);
            });
            ui.horizontal(|ui| {
                channel_strip(ui, theme, master, "Master", None, StripPart::Equalizer);
            });
        }
    });
}
