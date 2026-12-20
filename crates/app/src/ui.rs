//! Drawing code: the top bar, the track rows and the step grid.
//!
//! These functions only draw and report what the user did. Changes to the
//! cells go through [`Model`] methods, which keeps the rules in one place.

use drumapp_audio::{MAX_TRACKS, VARIANTS, variant_name};
use drumapp_engine::{Instrument, Step, StepDuration};
use eframe::egui::{
    self, Align, Align2, Color32, ComboBox, DragValue, FontId, Layout, Pos2, Rect, RichText, Role,
    ScrollArea, Sense, Shape, Stroke, StrokeKind, TextEdit, TextStyle, Theme, WidgetInfo,
};

use crate::theme;
use drumapp::model::{
    EqChoice, MAX_CELL_LEN, Model, Position, SoundChoice, StepChoice, StripChoice, TrackRow,
    playhead_step, step_beats,
};

/// Width of one beat on screen. Step squares are sized from this, so tracks line up in time.
const PIXELS_PER_BEAT: f32 = 96.0;
/// Height of a step square.
const STEP_HEIGHT: f32 = 28.0;
/// Steps narrower than this do not get their symbol drawn.
const MIN_WIDTH_FOR_SYMBOL: f32 = 16.0;
/// Space around a step square so neighbours do not touch.
const STEP_GAP: f32 = 2.0;
/// The top bar puts everything on one line when its cards are at least this wide.
const WIDE_TOP_BAR: f32 = 900.0;
/// The master card puts everything on one line when it is at least this wide.
const WIDE_MASTER_CARD: f32 = 910.0;
/// The width a track row keeps free at its right edge for the volume slider,
/// the equalizer button and the remove button.
const ROW_TOOLS_WIDTH: f32 = ROW_VOLUME_SLOT + ROW_EQ_BUTTON_WIDTH + theme::CONTROL_HEIGHT + 16.0;
/// The room for a track's volume slider and the number beside it.
const ROW_VOLUME_SLOT: f32 = 124.0;
/// The width of the button that opens a track's equalizer.
const ROW_EQ_BUTTON_WIDTH: f32 = 44.0;
/// The width of a track's compact volume slider.
const ROW_VOLUME_WIDTH: f32 = 56.0;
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
    /// The remove button.
    Remove,
}

/// What the user did in a row's sound drop-down.
enum SoundPick {
    /// One of the listed sounds was chosen.
    Choose(SoundChoice),
    /// "Load WAV…" was chosen. The app opens the file dialog, not the drawing code.
    LoadFile,
}

/// What a row asks for after one frame.
struct RowOutput {
    /// A change for the model, if the user made one.
    edit: Option<RowEdit>,
    /// "Load WAV…" was chosen for this row.
    wants_file: bool,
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

/// The small readouts in the transport card.
#[derive(Debug, Clone, Copy)]
pub struct Readouts<'a> {
    /// How the pattern lines up again, in words.
    pub realignment: &'a str,
    /// The output latency, in words, once known.
    pub latency: Option<&'a str>,
}

/// What the user did in the top bar during one frame.
#[derive(Debug, Default)]
pub struct TopBarOutput {
    /// The Play/Stop button was clicked.
    pub play_clicked: bool,
    /// A file button was clicked.
    pub file_action: Option<FileAction>,
}

/// Draws the top bar and reports what was clicked.
///
/// `beat` is the playback position while playing, `None` otherwise.
/// `readouts` are the small texts next to the beat. `audio_notice` is a sentence about a problem with the sound, drawn as a
/// warning chip.
pub fn top_bar(
    ui: &mut egui::Ui,
    bpm: &mut u16,
    master: &mut StripChoice,
    beat: Option<f64>,
    readouts: Readouts<'_>,
    audio_notice: Option<&str>,
    status: Option<&Status>,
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
            let (play_clicked, file_action) = transport_card(ui, theme, bpm, beat, readouts);
            master_card(ui, theme, master);
            if let Some(notice) = audio_notice {
                chip(ui, theme, true, notice);
            }
            if let Some(status) = status {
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
fn chip(ui: &mut egui::Ui, theme: Theme, warn: bool, text: &str) {
    let colours = theme::palette(theme);
    theme::chip_frame(theme, warn).show(ui, |ui| {
        if warn {
            ui.colored_label(colours.warn, text);
        } else {
            ui.label(text);
        }
    });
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

/// The first card: Play, tempo, the beat readout, how long the pattern takes to
/// realign, and the file buttons.
fn transport_card(
    ui: &mut egui::Ui,
    theme: Theme,
    bpm: &mut u16,
    beat: Option<f64>,
    readouts: Readouts<'_>,
) -> (bool, Option<FileAction>) {
    glass_card(ui, theme, |ui| {
        let wide = ui.available_width() >= WIDE_TOP_BAR;
        let mut file_action = None;
        let play_clicked = ui
            .horizontal(|ui| {
                let clicked = play_button(ui, theme, beat.is_some());
                ui.label(RichText::new("BPM").weak());
                ui.add(DragValue::new(bpm).range(BPM_RANGE).speed(0.5))
                    .accessible_name("Tempo in beats per minute");
                if let Some(position) = beat {
                    // Musicians count from beat 1. Whole beats only: a readout that
                    // changed every tenth would force ten redraws per beat.
                    ui.label(RichText::new(format!("Beat {:.0}", position.floor() + 1.0)).strong());
                }
                ui.label(RichText::new(readouts.realignment).small().weak());
                if let Some(latency) = readouts.latency {
                    ui.label(RichText::new(latency).small().weak());
                }
                if wide {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        file_action = file_buttons(ui, true);
                    });
                }
                clicked
            })
            .inner;
        if !wide {
            ui.horizontal(|ui| file_action = file_buttons(ui, false));
        }
        (play_clicked, file_action)
    })
}

/// The file buttons. `reversed` lays them out for a right-to-left line, so they still read in order.
fn file_buttons(ui: &mut egui::Ui, reversed: bool) -> Option<FileAction> {
    let mut buttons = [
        ("Open…", FileAction::Open),
        ("Save as…", FileAction::Save),
        ("Export MIDI…", FileAction::ExportMidi),
        ("Export WAV…", FileAction::ExportWav),
    ];
    if reversed {
        buttons.reverse();
    }
    let mut action = None;
    for (label, file_action) in buttons {
        if ui.button(label).clicked() {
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

/// Which controls of a channel strip [`channel_strip`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StripPart {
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
fn channel_strip(
    ui: &mut egui::Ui,
    theme: Theme,
    strip: &mut StripChoice,
    scope: &str,
    accent: Option<Color32>,
    part: StripPart,
) {
    // Slider handles must hide the rail behind them, so they get opaque fills.
    let [rest, hovered, pressed] = theme::slider_fills(theme);
    let visuals = ui.visuals_mut();
    visuals.widgets.inactive.bg_fill = rest;
    visuals.widgets.hovered.bg_fill = hovered;
    visuals.widgets.active.bg_fill = pressed;
    if let Some(accent) = accent {
        visuals.selection.bg_fill = accent;
    }
    if part != StripPart::Equalizer {
        ui.add(
            egui::Slider::new(&mut strip.volume, StripChoice::VOLUME_RANGE)
                .suffix("%")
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

/// Draws one row per track plus the "Add track" button.
///
/// `position` is the playback position in beats while playing, `None` otherwise.
/// Returns the index of the row whose "Load WAV…" entry was chosen, if any, so
/// the app can ask for a file.
pub fn track_list(
    ui: &mut egui::Ui,
    model: &mut Model,
    position: Option<Position>,
) -> Option<usize> {
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(ui, |ui| {
            ScrollArea::vertical()
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = theme::GRID;
                    let mut pending = None;
                    let mut wants_file = None;
                    let master_bpm = model.bpm;
                    for (index, row) in model.rows.iter_mut().enumerate() {
                        let playhead = position.map(|position| playhead_step(position, row));
                        let output = row_ui(ui, index, row, master_bpm, playhead);
                        if output.wants_file {
                            wants_file = Some(index);
                        }
                        pending = output.edit.map(|edit| (index, edit)).or(pending);
                    }
                    if let Some((index, edit)) = pending {
                        apply(model, index, edit);
                    }
                    let has_room = model.rows.len() < MAX_TRACKS;
                    let add = ui
                        .horizontal(|ui| {
                            ui.add_space(f32::from(theme::SIDE_MARGIN));
                            ui.add_enabled(has_room, egui::Button::new("Add track"))
                                .clicked()
                        })
                        .inner;
                    if add {
                        model.add_row();
                    }
                    ui.add_space(theme::GRID);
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
) -> RowOutput {
    let mut edit = None;
    let mut wants_file = false;
    let theme = theme::theme_of(ui);
    let accent = theme::instrument_accent(row.instrument, theme);
    glass_card(ui, theme, |ui| {
        ui.spacing_mut().item_spacing.y = theme::GRID;
        let eq_open_id = ui.make_persistent_id(("equalizer open", index));
        let eq_open = ui
            .data(|data| data.get_temp::<bool>(eq_open_id))
            .unwrap_or(false);
        // The volume, equalizer and remove buttons sit at the card's right
        // edge, on the first line, and the controls wrap in the room that is
        // left, so none of them can end up alone on a line of its own.
        ui.horizontal_top(|ui| {
            let controls_width = (ui.available_width() - ROW_TOOLS_WIDTH).max(0.0);
            ui.allocate_ui_with_layout(
                egui::vec2(controls_width, 0.0),
                Layout::left_to_right(Align::Center).with_main_wrap(true),
                |ui| {
                    instrument_dot(ui, theme, row.instrument);
                    instrument_picker(ui, index, row);
                    match sound_picker(ui, index, row) {
                        Some(SoundPick::Choose(sound)) => edit = Some(RowEdit::SetSound(sound)),
                        Some(SoundPick::LoadFile) => wants_file = true,
                        None => {}
                    }
                    step_picker(ui, index, row);
                    if let Some(tempo_edit) = own_tempo_controls(ui, index, row.own_bpm, master_bpm)
                    {
                        edit = Some(tempo_edit);
                    }
                    if let Some(length) = length_buttons(ui, row.cell.len().get()) {
                        edit = Some(RowEdit::SetLength(length));
                    }
                    let mut draft = row.notation.clone();
                    let response = ui.add(
                        TextEdit::singleline(&mut draft)
                            .font(TextStyle::Monospace)
                            // A cell never has more steps than this, so a paste is cut off.
                            .char_limit(MAX_CELL_LEN)
                            .desired_width(128.0),
                    );
                    if response.changed() {
                        edit = Some(RowEdit::SetNotation(draft));
                    }
                    response.accessible_name(format!("Track {} notation", index + 1));
                },
            );
            // Push the tools to the card's right edge, so they line up from row to row.
            ui.add_space((ui.available_width() - ROW_TOOLS_WIDTH).max(0.0));
            // The volume gets a slot of its own, so the buttons after it do not
            // move when the number beside the slider gets longer or shorter.
            let slot = egui::vec2(ROW_VOLUME_SLOT, theme::CONTROL_HEIGHT);
            ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().slider_width = ROW_VOLUME_WIDTH;
                let scope = format!("Track {}", index + 1);
                let part = StripPart::Volume;
                channel_strip(ui, theme, &mut row.strip, &scope, Some(accent), part);
            });
            // Something set behind the closed section is shown in bold.
            let label = RichText::new("EQ");
            let label = if row.strip.eq.is_flat() {
                label
            } else {
                label.strong()
            };
            let toggle = ui
                .add_sized(
                    [ROW_EQ_BUTTON_WIDTH, theme::CONTROL_HEIGHT],
                    egui::Button::selectable(eq_open, label).frame_when_inactive(true),
                )
                .on_hover_text("Show the equalizer")
                .accessible_name(format!("Track {} equalizer", index + 1));
            if toggle.clicked() {
                ui.data_mut(|data| data.insert_temp(eq_open_id, !eq_open));
            }
            let remove = ui
                .add(
                    egui::Button::new("×")
                        .min_size(egui::vec2(theme::CONTROL_HEIGHT, theme::CONTROL_HEIGHT)),
                )
                .on_hover_text("Remove this track")
                .accessible_name(format!("Remove track {}", index + 1));
            if remove.clicked() {
                edit = Some(RowEdit::Remove);
            }
        });
        if eq_open {
            ui.horizontal_wrapped(|ui| {
                let scope = format!("Track {}", index + 1);
                channel_strip(
                    ui,
                    theme,
                    &mut row.strip,
                    &scope,
                    Some(accent),
                    StripPart::Equalizer,
                );
            });
        }
        if let Some(error) = &row.notation_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(step_edit) = step_grid(ui, index, row, master_bpm, playhead) {
            edit = Some(step_edit);
        }
    });
    RowOutput { edit, wants_file }
}

/// A small dot in the instrument's colour, in front of the track's controls.
fn instrument_dot(ui: &mut egui::Ui, theme: Theme, instrument: Instrument) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, theme::CONTROL_HEIGHT), Sense::hover());
    let colour = theme::instrument_accent(instrument, theme);
    let centre = rect.center();
    ui.painter()
        .circle_filled(centre, 8.0, colour.gamma_multiply(0.25));
    ui.painter().circle_filled(centre, 4.5, colour);
}

/// The instrument drop-down.
fn instrument_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let combo = ComboBox::from_id_salt(("instrument", index))
        .selected_text(row.instrument.name())
        .width(98.0)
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
fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<SoundPick> {
    let mut edit = None;
    let combo = ComboBox::from_id_salt(("sound", index))
        .selected_text(row.sound_label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for variant in 0..VARIANTS {
                let selected = row.sound == SoundChoice::Builtin(variant);
                let name = variant_name(row.instrument, variant);
                if ui.selectable_label(selected, name).clicked() {
                    edit = Some(SoundPick::Choose(SoundChoice::Builtin(variant)));
                }
            }
            if matches!(row.sound, SoundChoice::Custom(_)) {
                // The current file, shown as chosen; clicking it changes nothing.
                let _ = ui.selectable_label(true, row.sound_label());
            }
            if ui.selectable_label(false, "Load WAV…").clicked() {
                edit = Some(SoundPick::LoadFile);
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
        .width(84.0)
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
    let label = format!("{length} steps");
    // The three parts are one group: if they do not fit in what is left of the
    // line, the whole group moves to the next line instead of being cut in two
    // (a lone "+" at the start of a line).
    let label_width = ui
        .painter()
        .layout_no_wrap(
            label.clone(),
            TextStyle::Body.resolve(ui.style()),
            egui::Color32::WHITE,
        )
        .size()
        .x;
    let spacing = ui.spacing().item_spacing.x;
    let group_width = 2.0 * theme::CONTROL_HEIGHT + label_width + 2.0 * spacing;
    if ui.available_size_before_wrap().x < group_width {
        ui.end_row();
    }
    let mut new_length = None;
    if ui
        .add_enabled(length > 1, egui::Button::new("-"))
        .on_hover_text("Shorter cell")
        .clicked()
    {
        new_length = Some(length.saturating_sub(1));
    }
    ui.label(RichText::new(label).weak());
    if ui
        .add_enabled(length < MAX_CELL_LEN, egui::Button::new("+"))
        .on_hover_text("Longer cell")
        .clicked()
    {
        new_length = Some(length.saturating_add(1));
    }
    new_length
}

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
                    paint_step(
                        ui,
                        rect.shrink(STEP_GAP),
                        *step,
                        row.instrument,
                        is_playhead,
                    );
                }
            });
        });
    edit
}

/// Draws one step tile: a rounded square in the instrument's colour, its symbol
/// in the middle and, for the step being played, a bright ring with a glow.
fn paint_step(
    ui: &egui::Ui,
    rect: egui::Rect,
    step: Step,
    instrument: Instrument,
    is_playhead: bool,
) {
    let theme = theme::theme_of(ui);
    let look = theme::step_look(theme, instrument, step);
    let painter = ui.painter();
    let radius = f32::from(theme::TILE_RADIUS);
    let mut fill = look.fill;
    if is_playhead {
        painter.add(theme::playhead_glow(theme, instrument).as_shape(rect, radius));
        if !step.is_sounding() {
            // A rest under the playhead lights up faintly, so the ring has something to hold.
            fill = theme::instrument_accent(instrument, theme).gamma_multiply(0.3);
        }
    }
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(rect, radius, look.outline, StrokeKind::Inside);
    if rect.width() >= MIN_WIDTH_FOR_SYMBOL && step.is_sounding() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            step.symbol(),
            FontId::monospace(14.0),
            look.symbol,
        );
    }
    if is_playhead {
        painter.rect_stroke(
            rect,
            radius + 1.0,
            theme::playhead_ring(theme),
            StrokeKind::Outside,
        );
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
