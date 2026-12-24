//! The controls at the left of a track: its instrument, sound, step duration, tempo and length.

use std::sync::Arc;

use eframe::egui::{self, Atom, Button, ComboBox, DragValue, IdSalt, RichText, TextStyle};
use syzygy_engine::{Instrument, Tempo};

use super::top_bar::tempo_control;
use super::tracks::RowEdit;
use super::{Section, control_name};
use syzygy::instrument::shelf::Shelf;
use syzygy::instrument::{MadeInstrument, TrackInstrument};
use syzygy::model::{MAX_CELL_LEN, SoundChoice, StepChoice, TUPLET_RANGE, TrackRow};
use syzygy::theme;
use syzygy::widgets::paint_dot;

/// How tall the instrument drop-down gets before it scrolls.
const MENU_HEIGHT: f32 = 420.0;
/// Room for "32 strokes over 32 beats" with both draggable numbers.
const TUPLET_WIDTH: f32 = 216.0;

/// What the user did in a row's sound drop-down.
pub(super) enum SoundPick {
    /// One of the listed sounds was chosen.
    Choose(SoundChoice),
    /// "Load WAV…" was chosen. The app opens the file dialog, not the drawing code.
    LoadFile,
}

/// The instruments to choose from besides the kit.
pub(super) struct Choices<'a> {
    /// Those that the pattern uses.
    pub(super) pattern: Vec<Arc<MadeInstrument>>,
    /// Those that any pattern can use.
    pub(super) shelf: &'a Shelf,
}

impl Choices<'_> {
    /// The lists to show, each with its title. An instrument is in the first
    /// one that has it.
    fn lists(&self) -> [(&'static str, Vec<&Arc<MadeInstrument>>); 3] {
        let mut seen: Vec<&Arc<MadeInstrument>> = Vec::new();
        let sources = [
            ("In this pattern", self.pattern.as_slice()),
            ("My instruments", self.shelf.own()),
            ("More instruments", self.shelf.shipped()),
        ];
        sources.map(|(title, source)| {
            let known = seen.len();
            seen.extend(
                source
                    .iter()
                    .filter(|made| {
                        let known = seen.get(..known).unwrap_or_default();
                        !known.contains(made)
                    })
                    .collect::<Vec<_>>(),
            );
            (title, seen.get(known..).unwrap_or_default().to_vec())
        })
    }
}

/// The instrument drop-down: the kit, the instruments that somebody made, and
/// what can be done to have another one. Returns whether the track is to get an
/// instrument of its own.
pub(super) fn instrument_picker(
    ui: &mut egui::Ui,
    index: usize,
    row: &mut TrackRow,
    choices: &Choices<'_>,
) -> bool {
    let mut make = false;
    let combo = ComboBox::from_id_salt(("instrument", row.id))
        .selected_text(row.instrument.name())
        .width(98.0)
        .height(MENU_HEIGHT)
        .show_ui(ui, |ui| {
            let mut chosen: Option<TrackInstrument> = None;
            for instrument in Instrument::ALL {
                let selected = row.instrument == instrument;
                if ui.selectable_label(selected, instrument.name()).clicked() {
                    chosen = Some(instrument.into());
                }
            }
            // Above the lists that grow, so that they are always in sight.
            ui.separator();
            if let Some(made) = row.instrument.made()
                && ui
                    .selectable_label(false, format!("Change {}…", made.name))
                    .clicked()
            {
                Section::Instrument.reveal(ui.ctx(), row.id);
            }
            if ui.selectable_label(false, "Make an instrument…").clicked() {
                Section::Instrument.reveal(ui.ctx(), row.id);
                make = true;
            }
            for (title, list) in choices.lists() {
                if !list.is_empty() {
                    ui.separator();
                    ui.label(RichText::new(title).small().weak());
                }
                for made in list {
                    let selected = row.instrument.made() == Some(made);
                    if made_entry(ui, selected, made).clicked() {
                        chosen = Some(Arc::clone(made).into());
                    }
                }
            }
            if let Some(chosen) = chosen {
                row.set_instrument(chosen);
            }
        });
    combo
        .response
        .accessible_name(control_name(index, "instrument"));
    make
}

/// A made instrument in the instrument drop-down, with a dot in its colour: a
/// pattern can have two of the same name.
fn made_entry(ui: &mut egui::Ui, selected: bool, made: &MadeInstrument) -> egui::Response {
    let dot = IdSalt::new("dot");
    let size = egui::Vec2::splat(ui.text_style_height(&TextStyle::Button));
    let entry = Button::selectable(selected, (Atom::custom(dot, size), made.name.as_str()));
    let entry = entry.atom_ui(ui);
    if let Some(rect) = entry.rect(dot) {
        let colour = theme::instrument_accent(made.tint, theme::theme_of(ui));
        paint_dot(ui.painter(), rect.center(), colour);
    }
    entry.response
}

/// The sound drop-down: the instrument's own sounds, the track's own file if it
/// has one, and "Load WAV…".
pub(super) fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<SoundPick> {
    let mut edit = None;
    let combo = ComboBox::from_id_salt(("sound", row.id))
        .selected_text(row.sound_label())
        .width(100.0)
        .show_ui(ui, |ui| {
            for (variant, name) in row.instrument.sound_names().into_iter().enumerate() {
                let selected = row.sound == SoundChoice::Builtin(variant);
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
    combo.response.accessible_name(control_name(index, "sound"));
    edit
}

/// The step-duration drop-down, plus the two numbers when a tuplet is chosen.
pub(super) fn step_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let selected = match row.step {
        StepChoice::Tuplet { .. } => "Tuplet".to_owned(),
        preset => preset.label(),
    };
    let combo = ComboBox::from_id_salt(("step", row.id))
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
        .accessible_name(control_name(index, "step duration"));
    if let StepChoice::Tuplet { strokes, beats } = &mut row.step {
        // Keep the phrase together: all of it goes to the next line, or none.
        if ui.available_size_before_wrap().x < TUPLET_WIDTH {
            ui.end_row();
        }
        ui.add(
            DragValue::new(strokes)
                .range(TUPLET_RANGE)
                .update_while_editing(false),
        )
        .accessible_name(control_name(index, "tuplet strokes"));
        ui.label("strokes over");
        ui.add(
            DragValue::new(beats)
                .range(TUPLET_RANGE)
                .update_while_editing(false),
        )
        .accessible_name(control_name(index, "tuplet beats"));
        ui.label("beats");
    }
}

/// The "Own tempo" checkbox and, when it is checked, the tempo control.
///
/// Returns a [`RowEdit::SetOwnBpm`] if the user changed something; it holds
/// `None` when the track follows the master tempo again. Checking the box starts from the
/// master tempo, so the track sounds unchanged until the number is dragged.
pub(super) fn own_tempo_controls(
    ui: &mut egui::Ui,
    index: usize,
    own_bpm: Option<Tempo>,
    master_bpm: Tempo,
) -> Option<RowEdit> {
    let mut change = None;
    let mut enabled = own_bpm.is_some();
    if ui
        .checkbox(&mut enabled, "Own tempo")
        .accessible_name(control_name(index, "own tempo"))
        .changed()
    {
        change = Some(RowEdit::SetOwnBpm(enabled.then_some(master_bpm)));
    }
    if let Some(mut tempo) = own_bpm {
        let response =
            tempo_control(ui, &mut tempo).accessible_name(control_name(index, "own tempo BPM"));
        if response.changed() {
            change = Some(RowEdit::SetOwnBpm(Some(tempo)));
        }
    }
    change
}

/// The length with its minus and plus buttons; returns the new length if one was pressed.
pub(super) fn length_buttons(ui: &mut egui::Ui, index: usize, length: usize) -> Option<usize> {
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
        .accessible_name(control_name(index, "shorter cell"))
        .clicked()
    {
        new_length = Some(length.saturating_sub(1));
    }
    ui.label(RichText::new(label).weak());
    if ui
        .add_enabled(length < MAX_CELL_LEN, egui::Button::new("+"))
        .on_hover_text("Longer cell")
        .accessible_name(control_name(index, "longer cell"))
        .clicked()
    {
        new_length = Some(length.saturating_add(1));
    }
    new_length
}
