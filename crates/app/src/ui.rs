//! Drawing code: the top bar, the track rows and the step grid.
//!
//! These functions only draw and report what the user did. Changes to the
//! cells go through [`Model`] methods, which keeps the rules in one place.

use drumapp_audio::{MAX_TRACKS, VARIANTS, variant_name};
use drumapp_engine::{Instrument, Step, StepDuration};
use eframe::egui::{
    self, Align2, Color32, ComboBox, DragValue, FontId, Role, ScrollArea, Sense, Stroke,
    StrokeKind, TextEdit, TextStyle, Visuals, WidgetInfo,
};

use drumapp::model::{
    EqChoice, MAX_CELL_LEN, Model, SoundChoice, StepChoice, TrackRow, playhead_step, step_beats,
};

/// Width of one beat on screen. Step squares are sized from this, so tracks line up in time.
const PIXELS_PER_BEAT: f32 = 96.0;
/// Height of a step square.
const STEP_HEIGHT: f32 = 28.0;
/// Steps narrower than this do not get their symbol drawn.
const MIN_WIDTH_FOR_SYMBOL: f32 = 16.0;
/// Space around a step square so neighbours do not touch.
const STEP_GAP: f32 = 1.0;
/// The tempo range of the tempo control; the same as the engine's.
const BPM_RANGE: std::ops::RangeInclusive<u16> = 20..=400;

/// Something the user did to a row that needs the [`Model`] to act on it.
enum RowEdit {
    /// Left click on the step with this index.
    CycleStep(usize),
    /// Right click on the step with this index.
    ClearStep(usize),
    /// The new cell length.
    SetLength(usize),
    /// New text in the notation field.
    SetNotation(String),
    /// A new own tempo, or `None` to follow the master tempo again.
    SetOwnBpm(Option<u16>),
    /// A different sound was chosen from the list.
    SetSound(SoundChoice),
    /// "Load WAV…" was chosen. The app opens the file dialog, not the drawing code.
    PickSoundFile,
    /// The remove button.
    Remove,
}

/// A file button in the top bar that was clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileAction {
    /// "Open…": load a pattern file.
    Open,
    /// "Save as…": write the pattern to a file.
    Save,
    /// "Export MIDI…": write a Standard MIDI File.
    ExportMidi,
    /// "Export WAV…": write a WAV file.
    ExportWav,
}

/// The result of the last file action, shown next to the file buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// What happened, in a sentence.
    pub text: String,
    /// Whether it failed, which draws the text in the warning colour.
    pub is_error: bool,
}

/// What the user did in the top bar during one frame.
#[derive(Debug, Default)]
pub struct TopBarOutput {
    /// The Play/Stop button was clicked.
    pub play_clicked: bool,
    /// The equalizer's Reset button was clicked.
    pub reset_eq: bool,
    /// A file button was clicked.
    pub file_action: Option<FileAction>,
}

/// Draws the top bar and reports what was clicked.
///
/// `beat` is the playback position while playing, `None` otherwise.
pub fn top_bar(
    ui: &mut egui::Ui,
    bpm: &mut u16,
    eq: &mut EqChoice,
    beat: Option<f64>,
    realignment: &str,
    audio_error: Option<&str>,
    status: Option<&Status>,
) -> TopBarOutput {
    egui::Panel::top("top_bar")
        .show(ui, |ui| {
            let play_clicked = ui
                .horizontal(|ui| {
                    let label = if beat.is_some() { "Stop" } else { "Play" };
                    let clicked = ui.button(label).clicked();
                    ui.label("BPM");
                    ui.add(DragValue::new(bpm).range(BPM_RANGE).speed(0.5))
                        .accessible_name("Tempo in beats per minute");
                    if let Some(position) = beat {
                        // Musicians count from beat 1. Whole beats only: a readout that
                        // changed every tenth would force ten redraws per beat.
                        ui.label(format!("Beat {:.0}", position.floor() + 1.0));
                    }
                    ui.separator();
                    ui.label(realignment);
                    clicked
                })
                .inner;
            let reset_eq = equalizer_bar(ui, eq);
            let file_action = file_bar(ui, status);
            if let Some(error) = audio_error {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("No sound: {error}. You can still edit patterns."),
                );
            }
            TopBarOutput {
                play_clicked,
                reset_eq,
                file_action,
            }
        })
        .inner
}

/// The equalizer group: three sliders in whole decibels and a reset button.
///
/// Returns whether Reset was clicked. `eq` is a copy for the sliders to edit;
/// the app hands it to the model, which keeps it in range.
fn equalizer_bar(ui: &mut egui::Ui, eq: &mut EqChoice) -> bool {
    ui.horizontal(|ui| {
        ui.label("Equalizer");
        for (label, name, value) in [
            ("Low", "Equalizer low", &mut eq.low),
            ("Mid", "Equalizer mid", &mut eq.mid),
            ("High", "Equalizer high", &mut eq.high),
        ] {
            ui.label(label);
            ui.add(
                egui::Slider::new(value, EqChoice::RANGE)
                    .suffix(" dB")
                    .integer()
                    .handle_shape(egui::style::HandleShape::Circle),
            )
            .accessible_name(name);
        }
        let reset = ui
            .add_enabled(!eq.is_flat(), egui::Button::new("Reset"))
            .accessible_name("Reset equalizer");
        // The model does the resetting, like every other change.
        reset.clicked()
    })
    .inner
}

/// The line of file buttons with the status of the last action after them.
fn file_bar(ui: &mut egui::Ui, status: Option<&Status>) -> Option<FileAction> {
    ui.horizontal(|ui| {
        let mut action = None;
        for (label, file_action) in [
            ("Open…", FileAction::Open),
            ("Save as…", FileAction::Save),
            ("Export MIDI…", FileAction::ExportMidi),
            ("Export WAV…", FileAction::ExportWav),
        ] {
            if ui.button(label).clicked() {
                action = Some(file_action);
            }
        }
        if let Some(status) = status {
            ui.separator();
            if status.is_error {
                ui.colored_label(ui.visuals().warn_fg_color, &status.text);
            } else {
                ui.label(&status.text);
            }
        }
        action
    })
    .inner
}

/// Draws one row per track plus the "Add track" button.
///
/// `position` is the playback position in beats while playing, `None` otherwise.
/// Returns the index of the row whose "Load WAV…" entry was chosen, if any, so
/// the app can ask for a file.
pub fn track_list(ui: &mut egui::Ui, model: &mut Model, position: Option<f64>) -> Option<usize> {
    egui::CentralPanel::default()
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    let mut pending = None;
                    let mut wants_file = None;
                    let master_bpm = model.bpm;
                    for (index, row) in model.rows.iter_mut().enumerate() {
                        let playhead = position.map(|beats| playhead_step(beats, row, master_bpm));
                        match row_ui(ui, index, row, master_bpm, playhead) {
                            Some(RowEdit::PickSoundFile) => wants_file = Some(index),
                            Some(edit) => pending = Some((index, edit)),
                            None => {}
                        }
                    }
                    if let Some((index, edit)) = pending {
                        apply(model, index, edit);
                    }
                    let has_room = model.rows.len() < MAX_TRACKS;
                    if ui
                        .add_enabled(has_room, egui::Button::new("Add track"))
                        .clicked()
                    {
                        model.add_row();
                    }
                    wants_file
                })
                .inner
        })
        .inner
}

/// Hands a row edit to the model.
fn apply(model: &mut Model, row: usize, edit: RowEdit) {
    match edit {
        RowEdit::CycleStep(step) => model.cycle_step(row, step),
        RowEdit::ClearStep(step) => model.clear_step(row, step),
        RowEdit::SetLength(length) => model.set_length(row, length),
        RowEdit::SetNotation(text) => model.set_notation(row, &text),
        RowEdit::SetOwnBpm(own_bpm) => model.set_own_bpm(row, own_bpm),
        RowEdit::SetSound(sound) => model.set_sound(row, sound),
        // Needs a file dialog, which `track_list` hands to the app instead.
        RowEdit::PickSoundFile => {}
        RowEdit::Remove => model.remove_row(row),
    }
}

/// Draws one track. Instrument and step-duration choices change the row directly.
fn row_ui(
    ui: &mut egui::Ui,
    index: usize,
    row: &mut TrackRow,
    master_bpm: u16,
    playhead: Option<usize>,
) -> Option<RowEdit> {
    let mut edit = None;
    ui.group(|ui| {
        ui.set_width(ui.available_width());
        // Wraps onto a second line when the window is too narrow for every control.
        ui.horizontal_wrapped(|ui| {
            instrument_picker(ui, index, row);
            if let Some(sound_edit) = sound_picker(ui, index, row) {
                edit = Some(sound_edit);
            }
            step_picker(ui, index, row);
            if let Some(tempo_edit) = own_tempo_controls(ui, index, row.own_bpm, master_bpm) {
                edit = Some(tempo_edit);
            }
            if let Some(length) = length_buttons(ui, row.cell.len().get()) {
                edit = Some(RowEdit::SetLength(length));
            }
            let mut draft = row.notation.clone();
            let response = ui.add(
                TextEdit::singleline(&mut draft)
                    .font(TextStyle::Monospace)
                    .desired_width(160.0),
            );
            if response.changed() {
                edit = Some(RowEdit::SetNotation(draft));
            }
            response.accessible_name(format!("Track {} notation", index + 1));
            let remove = ui
                .button("×")
                .on_hover_text("Remove this track")
                .accessible_name(format!("Remove track {}", index + 1));
            if remove.clicked() {
                edit = Some(RowEdit::Remove);
            }
        });
        if let Some(error) = &row.notation_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(step_edit) = step_grid(ui, index, row, master_bpm, playhead) {
            edit = Some(step_edit);
        }
    });
    edit
}

/// The instrument drop-down.
fn instrument_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let combo = ComboBox::from_id_salt(("instrument", index))
        .selected_text(row.instrument.name())
        .width(90.0)
        .show_ui(ui, |ui| {
            for instrument in Instrument::ALL {
                ui.selectable_value(&mut row.instrument, instrument, instrument.name());
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} instrument", index + 1));
}

/// The sound drop-down: the built-in sounds, the loaded file if any, and "Load WAV…".
fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<RowEdit> {
    let mut edit = None;
    let combo = ComboBox::from_id_salt(("sound", index))
        .selected_text(row.sound_label())
        .width(110.0)
        .show_ui(ui, |ui| {
            for variant in 0..VARIANTS {
                let selected = row.sound == SoundChoice::Builtin(variant);
                let name = variant_name(row.instrument, variant);
                if ui.selectable_label(selected, name).clicked() {
                    edit = Some(RowEdit::SetSound(SoundChoice::Builtin(variant)));
                }
            }
            if matches!(row.sound, SoundChoice::Custom(_)) {
                // The current file, shown as chosen; clicking it changes nothing.
                let _ = ui.selectable_label(true, row.sound_label());
            }
            if ui.selectable_label(false, "Load WAV…").clicked() {
                edit = Some(RowEdit::PickSoundFile);
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} sound", index + 1));
    edit
}

/// The step-duration drop-down, plus the two numbers when a tuplet is chosen.
fn step_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let selected = match row.step {
        StepChoice::Tuplet { .. } => "Tuplet".to_owned(),
        preset => preset.label(),
    };
    let combo = ComboBox::from_id_salt(("step", index))
        .selected_text(selected)
        .width(90.0)
        .show_ui(ui, |ui| {
            for preset in StepChoice::PRESETS {
                ui.selectable_value(&mut row.step, preset, preset.label());
            }
            let is_tuplet = matches!(row.step, StepChoice::Tuplet { .. });
            if ui.selectable_label(is_tuplet, "Tuplet").clicked() && !is_tuplet {
                row.step = StepChoice::DEFAULT_TUPLET;
            }
        });
    combo
        .response
        .accessible_name(format!("Track {} step duration", index + 1));
    if let StepChoice::Tuplet { strokes, beats } = &mut row.step {
        ui.add(DragValue::new(strokes).range(1..=32))
            .accessible_name(format!("Track {} tuplet strokes", index + 1));
        ui.label("strokes over");
        ui.add(DragValue::new(beats).range(1..=32))
            .accessible_name(format!("Track {} tuplet beats", index + 1));
        ui.label("beats");
    }
}

/// The "Own tempo" checkbox and, when it is checked, the tempo control.
///
/// Returns a [`RowEdit::SetOwnBpm`] if the user changed something; it holds
/// `None` when the track follows the master tempo again. Checking the box starts from the
/// master tempo, so the track sounds unchanged until the number is dragged.
fn own_tempo_controls(
    ui: &mut egui::Ui,
    index: usize,
    own_bpm: Option<u16>,
    master_bpm: u16,
) -> Option<RowEdit> {
    let mut change = None;
    let mut enabled = own_bpm.is_some();
    if ui
        .checkbox(&mut enabled, "Own tempo")
        .accessible_name(format!("Track {} own tempo", index + 1))
        .changed()
    {
        change = Some(RowEdit::SetOwnBpm(enabled.then_some(master_bpm)));
    }
    if let Some(mut bpm) = own_bpm {
        let response = ui
            .add(DragValue::new(&mut bpm).range(BPM_RANGE).speed(0.5))
            .accessible_name(format!("Track {} own tempo BPM", index + 1));
        if response.changed() {
            change = Some(RowEdit::SetOwnBpm(Some(bpm)));
        }
    }
    change
}

/// The length with its minus and plus buttons; returns the new length if one was pressed.
fn length_buttons(ui: &mut egui::Ui, length: usize) -> Option<usize> {
    let mut new_length = None;
    if ui
        .add_enabled(length > 1, egui::Button::new("-"))
        .on_hover_text("Shorter cell")
        .clicked()
    {
        new_length = Some(length.saturating_sub(1));
    }
    ui.label(format!("{length} steps"));
    if ui
        .add_enabled(length < MAX_CELL_LEN, egui::Button::new("+"))
        .on_hover_text("Longer cell")
        .clicked()
    {
        new_length = Some(length.saturating_add(1));
    }
    new_length
}

/// The row of step squares. Each is as wide as its step lasts.
fn step_grid(
    ui: &mut egui::Ui,
    index: usize,
    row: &TrackRow,
    master_bpm: u16,
    playhead: Option<usize>,
) -> Option<RowEdit> {
    let mut edit = None;
    let width = step_width(row.effective_step(master_bpm));
    ScrollArea::horizontal()
        .id_salt(("grid", index))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (step_index, step) in row.cell.steps().iter().enumerate() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, STEP_HEIGHT), Sense::click());
                    response.widget_info(|| {
                        WidgetInfo::labeled(
                            Role::Button,
                            true,
                            format!(
                                "{} step {}: {}",
                                row.instrument.name(),
                                step_index + 1,
                                step_name(*step)
                            ),
                        )
                    });
                    if response.clicked() {
                        edit = Some(RowEdit::CycleStep(step_index));
                    }
                    if response.secondary_clicked() {
                        edit = Some(RowEdit::ClearStep(step_index));
                    }
                    let is_playhead = playhead == Some(step_index);
                    paint_step(ui, rect.shrink(STEP_GAP), *step, is_playhead);
                }
            });
        });
    edit
}

/// Draws one step square.
fn paint_step(ui: &egui::Ui, rect: egui::Rect, step: Step, is_playhead: bool) {
    let visuals = ui.visuals();
    let painter = ui.painter();
    let outline = Stroke::new(1.0, visuals.weak_text_color());
    match step_fill(visuals, step) {
        Some(fill) => {
            painter.rect_filled(rect, 3.0, fill);
        }
        None => {
            painter.rect_stroke(rect, 3.0, outline, StrokeKind::Inside);
        }
    }
    if rect.width() >= MIN_WIDTH_FOR_SYMBOL && step.is_sounding() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            step.symbol(),
            FontId::monospace(14.0),
            visuals.extreme_bg_color,
        );
    }
    if is_playhead {
        let highlight = Stroke::new(3.0, visuals.warn_fg_color);
        painter.rect_stroke(rect.expand(1.0), 3.0, highlight, StrokeKind::Inside);
    }
}

/// The fill for a step, or `None` for a rest (which only gets an outline).
///
/// The fills are the theme's own strong text colour at different strengths, so they
/// read well on both the dark and the light theme.
fn step_fill(visuals: &Visuals, step: Step) -> Option<Color32> {
    let base = visuals.strong_text_color();
    match step {
        Step::Rest => None,
        Step::Ghost => Some(base.gamma_multiply(0.25)),
        Step::Stroke => Some(base.gamma_multiply(0.6)),
        Step::Accent => Some(base),
    }
}

/// The step square width in pixels: proportional to how long the step lasts in master beats.
fn step_width(step: StepDuration) -> f32 {
    // Step lengths are between 1/32 and 32 beats; narrower or wider than
    // this is clamped so a square never vanishes or fills the screen.
    let beats = step_beats(step).clamp(1.0 / 32.0, 32.0);
    PIXELS_PER_BEAT * to_f32(beats)
}

/// Converts a small positive number to `f32` for drawing.
// Pixel maths: the value is between 1/32 and 32, well within `f32` precision.
#[expect(clippy::cast_possible_truncation)]
const fn to_f32(value: f64) -> f32 {
    value as f32
}

/// A step's strength in words, for screen readers and tests.
const fn step_name(step: Step) -> &'static str {
    match step {
        Step::Rest => "rest",
        Step::Ghost => "ghost",
        Step::Stroke => "stroke",
        Step::Accent => "accent",
    }
}
