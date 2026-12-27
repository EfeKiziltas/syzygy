//! The cards above the tracks: transport, files and the master strip.

use eframe::egui::{
    self, Align2, FontId, Pos2, Rect, RichText, Role, Sense, Shape, Stroke, StrokeKind, Theme,
    WidgetInfo,
};
use syzygy_engine::Tempo;

use super::glass_card;
use super::metronome::{metronome_settings, metronome_switch};
use super::notices::notice_chips;
use super::strip::{StripPart, channel_strip};
use crate::menu::{Export, MenuAction};
use syzygy::notice::{Notices, Topic};
use syzygy::theme;
use syzygy::transport::Command;
use syzygy::widgets::{paint_focus, whole_number};
use syzygy_document::metronome::MetronomeChoice;
use syzygy_document::model::{BPM_RANGE, StripChoice};

/// The master card puts everything on one line when it is at least this wide.
const WIDE_MASTER_CARD: f32 = 910.0;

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
    /// Play can be cancelled even before there is a position to show.
    pub command: Command,
    /// Where playback is, in words; `None` while it is stopped.
    pub place: Option<&'a str>,
    /// How the pattern lines up again, in words.
    pub realignment: &'a str,
    /// A link to the score when limb checks need attention.
    pub limbs: Option<&'a str>,
    /// The output latency, in words, once known.
    pub latency: Option<&'a str>,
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
    master: &mut StripChoice,
    metronome: &mut MetronomeChoice,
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
            let (play_clicked, file_action) = transport_card(ui, theme, bpm, metronome, info);
            master_card(ui, theme, master);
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
    metronome: &mut MetronomeChoice,
    info: TopBarInfo<'_>,
) -> (bool, Option<MenuAction>) {
    glass_card(ui, theme, |ui| {
        let play_clicked = ui
            .horizontal_wrapped(|ui| {
                let clicked = play_button(ui, theme, info.command == Command::Stop);
                ui.label(RichText::new("BPM").weak());
                tempo_control(ui, bpm).accessible_name("Tempo in beats per minute");
                metronome_switch(ui, metronome);
                if let Some(place) = info.place {
                    ui.label(RichText::new(place).strong());
                }
                ui.label(RichText::new(info.realignment).small().weak());
                if let Some(label) = info.limbs {
                    super::overview::limb_link(ui, label);
                }
                if let Some(latency) = info.latency {
                    ui.add(egui::Label::new(RichText::new(latency).small().weak()).extend());
                }
                clicked
            })
            .inner;
        if metronome.on {
            metronome_settings(ui, theme, metronome);
        }
        let file_action = ui.horizontal(|ui| file_buttons(ui, info)).inner;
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
        let enabled = match info.exports {
            Exports::Busy => false,
            Exports::Ready { overview_shown } => match format {
                Export::Midi | Export::Wav => true,
                Export::Overview => overview_shown,
            },
        };
        (format.label(), MenuAction::Export(format), enabled)
    });
    let history = [
        ("Undo", MenuAction::Undo, info.can_undo),
        ("Redo", MenuAction::Redo, info.can_redo),
    ];
    let buttons = files.into_iter().chain(exports).chain(history);
    let mut action = None;
    for (label, file_action, enabled) in buttons {
        if !enabled {
            // Give the inactive button its own identity so a delayed press
            // cannot trigger it just as it becomes available.
            ui.add_enabled_ui(false, |ui| ui.button(label));
        } else if ui.button(label).clicked() {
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
    // A press on Stop belongs to Stop, even if a replacement device is
    // ready to play before the press reaches this frame.
    let (button, rect) = ui.allocate_space(theme::PLAY_SIZE);
    let response = ui.interact(rect, button.with(playing), Sense::click());
    if ui.memory(|memory| memory.has_focus(button.with(!playing))) {
        response.request_focus();
    }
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
    paint_focus(ui, &response, rect, radius);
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
