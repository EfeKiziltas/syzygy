//! The controls at the left of a track: its instrument, sound, step duration, tempo and length.

use std::borrow::Cow;
use std::sync::Arc;

use eframe::egui::{self, Atom, Button, ComboBox, IdSalt, RichText, TextStyle};
use syzygy_engine::{Assignment, Instrument, Limb, Tempo};

use super::control_name;
use super::row_edit::RowEdit;
use super::top_bar::tempo_control;
use syzygy::maker::kit_sound_list;
use syzygy::theme;
use syzygy::widgets::{drop_down, list_choice, paint_dot, whole_number};
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_document::instrument::shelf::Shelf;
use syzygy_document::instrument::{MadeInstrument, TrackInstrument};
use syzygy_document::model::{MAX_CELL_LEN, SoundChoice, StepChoice, TUPLET_RANGE, TrackRow};

/// How tall the instrument drop-down gets before it scrolls.
const MENU_HEIGHT: f32 = 420.0;
/// Room for "32 steps over 32 beats" with both draggable numbers.
const TUPLET_WIDTH: f32 = 216.0;
const TUPLET_HELP: &str = "How far apart the steps are. The pattern length is set separately.";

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
    pub(super) pattern: Vec<(usize, Arc<MadeInstrument>)>,
    /// Those that any pattern can use.
    pub(super) shelf: &'a Shelf,
}

/// What the user did in a row's instrument drop-down.
enum InstrumentPick {
    /// One of the listed instruments was chosen.
    Choose(TrackInstrument),
    /// The track is to get one of its own.
    Make,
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
    let list = ComboBox::from_id_salt(("instrument", row.id))
        .selected_text(row.instrument.name())
        .width(98.0)
        .height(MENU_HEIGHT);
    let name = control_name(index, "instrument");
    let picked = drop_down(ui, list, &name, |ui| instrument_entries(ui, row, choices));
    match picked.inner {
        Some(InstrumentPick::Choose(chosen)) => row.set_instrument(chosen),
        Some(InstrumentPick::Make) => return true,
        None => {}
    }
    false
}

/// What is in the instrument drop-down. Returns what was picked.
fn instrument_entries(
    ui: &mut egui::Ui,
    row: &TrackRow,
    choices: &Choices<'_>,
) -> Option<InstrumentPick> {
    let mut picked = None;
    for instrument in Instrument::ALL {
        let selected = row.instrument == instrument;
        if ui.selectable_label(selected, instrument.name()).clicked() {
            picked = Some(InstrumentPick::Choose(instrument.into()));
        }
    }
    // Above the lists that grow, so that they are always in sight.
    ui.separator();
    let own = row.instrument.made().map_or_else(
        || format!("Make my own {}…", row.instrument.name()),
        |made| format!("Make a copy of {}…", made.name),
    );
    if list_choice(ui, ("copy", sound_target(ui, row)), false, own).clicked() {
        picked = Some(InstrumentPick::Make);
    }
    if let Some(chosen) = made_instruments(ui, row, choices) {
        picked = Some(InstrumentPick::Choose(chosen.into()));
    }
    picked
}

/// Keep sharing an instrument already in the pattern. Taking one off the
/// shelf starts an independent draft, even if it was saved in this window.
fn made_instruments(
    ui: &mut egui::Ui,
    row: &TrackRow,
    choices: &Choices<'_>,
) -> Option<Arc<MadeInstrument>> {
    let mut picked = None;
    let mut seen = Vec::new();
    let in_kit = |made: &MadeInstrument| {
        Instrument::ALL
            .iter()
            .any(|instrument| instrument.name() == made.name.as_str())
    };
    let heading = |ui: &mut egui::Ui, title| {
        ui.separator();
        ui.label(RichText::new(title).small().weak());
    };
    if !choices.pattern.is_empty() {
        heading(ui, "In this pattern");
    }
    for (index, made) in &choices.pattern {
        seen.push(made);
        let namesake = choices
            .pattern
            .iter()
            .any(|(track, other)| track != index && other.name == made.name)
            || choices
                .shelf
                .own()
                .iter()
                .chain(choices.shelf.shipped())
                .any(|other| other.name == made.name && other != made);
        let label = if namesake || in_kit(made) {
            Cow::Owned(format!("{} · Track {}", made.name, index + 1))
        } else {
            Cow::Borrowed(made.name.as_str())
        };
        let selected = row
            .instrument
            .made()
            .is_some_and(|current| Arc::ptr_eq(current, made));
        if made_entry(ui, selected, made, &label).clicked() {
            picked = Some(Arc::clone(made));
        }
    }
    for (title, source, list) in [
        ("My instruments", "Saved", choices.shelf.own()),
        ("More instruments", "App", choices.shelf.shipped()),
    ] {
        let start = seen.len();
        for made in list {
            // Shelf names are unique within each list. Only earlier
            // sections can have an identical instrument or a namesake.
            let mut namesakes = seen
                .iter()
                .take(start)
                .filter(|other| other.name == made.name);
            if namesakes.clone().any(|&other| other == made) {
                continue;
            }
            let label = if namesakes.next().is_some() || in_kit(made) {
                Cow::Owned(format!("{} · {source}", made.name))
            } else {
                Cow::Borrowed(made.name.as_str())
            };
            if seen.len() == start {
                heading(ui, title);
            }
            seen.push(made);
            if made_entry(ui, false, made, &label).clicked() {
                picked = Some(Arc::new(made.independent_copy()));
            }
        }
    }
    picked
}

/// A made instrument in the drop-down, with a dot in its colour.
fn made_entry(
    ui: &mut egui::Ui,
    selected: bool,
    made: &MadeInstrument,
    label: &str,
) -> egui::Response {
    let dot = IdSalt::new("dot");
    let size = egui::Vec2::splat(ui.text_style_height(&TextStyle::Button));
    let entry = Button::selectable(selected, (Atom::custom(dot, size), label));
    let entry = ui.push_id(made.sounds.id(0), |ui| entry.atom_ui(ui)).inner;
    if let Some(rect) = entry.rect(dot) {
        let colour = theme::instrument_accent(made.tint, theme::theme_of(ui));
        paint_dot(ui.painter(), rect.center(), colour);
    }
    entry.response
}

/// A delayed copy or WAV choice must still have the same sound underneath.
fn sound_target(ui: &egui::Ui, row: &TrackRow) -> egui::Id {
    let draft = row
        .instrument
        .made()
        .map(|made| syzygy::maker::DraftId::of(ui.ctx(), made));
    egui::Id::NULL.with((draft, row.sound.source(&row.instrument)))
}

/// The sound drop-down: the instrument's own sounds, the track's own file if it
/// has one, and "Load WAV…".
pub(super) fn sound_picker(ui: &mut egui::Ui, index: usize, row: &TrackRow) -> Option<SoundPick> {
    let list = ComboBox::from_id_salt(("sound", row.id))
        .selected_text(row.sound_label())
        .width(154.0)
        .height(MENU_HEIGHT)
        .truncate();
    let picked = drop_down(ui, list, &control_name(index, "sound"), |ui| {
        let current = row.sound.file.is_none().then_some(row.sound.variant);
        let variant = match &row.instrument {
            TrackInstrument::Kit(instrument) => {
                kit_sound_list(ui, Kit::shipped(), *instrument, current).map(Preset::variant)
            }
            TrackInstrument::Made(made) => {
                let mut picked = None;
                for (i, sound) in made.sounds.iter().enumerate() {
                    if list_choice(
                        ui,
                        made.sounds.id(i),
                        current == Some(i),
                        sound.name.as_str(),
                    )
                    .clicked()
                    {
                        picked = Some(i);
                    }
                }
                picked
            }
        };
        let mut picked = variant.map(|i| SoundPick::Choose(SoundChoice::builtin(i)));
        // The current file, shown as chosen; clicking it changes nothing.
        if row.sound.file.is_some() {
            ui.separator();
            if ui.selectable_label(true, row.sound_label()).clicked() {
                picked = Some(SoundPick::Choose(row.sound.clone()));
            }
            let stroke = row.instrument.sound_label(row.sound.variant);
            let note = row.selected_sound().key.number();
            ui.small(format!("Replaces {stroke} (MIDI {note})"));
        }
        let target = sound_target(ui, row);
        let load = list_choice(ui, ("load", target), false, "Load WAV…").on_hover_text(
            "Choose a sound first. The WAV keeps its playing technique and MIDI note.",
        );
        if load.clicked() {
            picked = Some(SoundPick::LoadFile);
        }
        picked
    });
    picked.inner
}

/// A fixed limb applies to this track. Otherwise each stroke is free to use
/// either hand, or follows the pedal of the selected sound.
pub(super) fn limb_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let automatic = Assignment::automatic(row.selected_sound().articulation);
    let selected = match (row.limb, automatic) {
        (Some(limb), _) => RichText::new(limb.name()),
        (None, Assignment::EitherHand) => RichText::new("Either hand"),
        (None, Assignment::Fixed(foot)) => RichText::new(format!("Auto · {}", foot.code())),
    };
    let list = ComboBox::from_id_salt(("limb", row.id))
        .selected_text(selected)
        .width(116.0);
    let picked = drop_down(ui, list, &control_name(index, "limb"), |ui| {
        let label = match automatic {
            Assignment::EitherHand => "Either hand".to_owned(),
            Assignment::Fixed(foot) => format!("Automatic · {}", foot.name()),
        };
        let mut picked = list_choice(
            ui,
            ("auto", row.selected_sound().articulation),
            row.limb.is_none(),
            label,
        )
        .clicked()
        .then_some(None);
        for limb in Limb::ALL {
            if row.can_use(limb)
                && list_choice(ui, limb, row.limb == Some(limb), limb.name()).clicked()
            {
                picked = Some(Some(limb));
            }
        }
        picked
    });
    if let Some(limb) = picked.inner {
        row.limb = limb;
    }
}

fn label_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            TextStyle::Body.resolve(ui.style()),
            egui::Color32::WHITE,
        )
        .size()
        .x
}

// A long pasted number can leave no room for the unit. A label split
// across lines takes extra IDs, moving the targets of queued edits.
pub(super) fn unit_label(ui: &mut egui::Ui, unit: &str) {
    if ui.available_size_before_wrap().x < label_width(ui, unit) {
        ui.end_row();
    }
    ui.label(unit);
}

/// The step-duration drop-down, plus the two numbers when a tuplet is chosen.
pub(super) fn step_picker(ui: &mut egui::Ui, index: usize, row: &mut TrackRow) {
    let selected = match row.step {
        StepChoice::Tuplet { .. } => "Tuplet".to_owned(),
        preset => preset.label(),
    };
    let list = ComboBox::from_id_salt(("step", row.id))
        .selected_text(selected)
        .width(84.0);
    let picked = drop_down(ui, list, &control_name(index, "step duration"), |ui| {
        let mut picked = None;
        for preset in StepChoice::PRESETS {
            if ui
                .selectable_label(row.step == preset, preset.label())
                .clicked()
            {
                picked = Some(preset);
            }
        }
        let is_tuplet = matches!(row.step, StepChoice::Tuplet { .. });
        if ui.selectable_label(is_tuplet, "Tuplet").clicked() {
            // One that is chosen already keeps its numbers.
            let kept = is_tuplet.then_some(row.step);
            picked = Some(kept.unwrap_or(StepChoice::DEFAULT_TUPLET));
        }
        picked
    });
    row.step = picked.inner.unwrap_or(row.step);
    if let StepChoice::Tuplet { strokes, beats } = &mut row.step {
        // Keep the phrase together: all of it goes to the next line, or none.
        if ui.available_size_before_wrap().x < TUPLET_WIDTH {
            ui.end_row();
        }
        whole_number(ui, strokes, TUPLET_RANGE)
            .on_hover_text(TUPLET_HELP)
            .accessible_name(control_name(index, "tuplet steps"));
        let unit = if *strokes == 1 {
            "step over"
        } else {
            "steps over"
        };
        unit_label(ui, unit);
        whole_number(ui, beats, TUPLET_RANGE)
            .on_hover_text(TUPLET_HELP)
            .accessible_name(control_name(index, "tuplet beats"));
        let unit = if *beats == 1 { "beat" } else { "beats" };
        unit_label(ui, unit);
    } else {
        // Reserve both numbers and labels so queued tempo edits keep their target.
        ui.skip_ahead_auto_ids(4);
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
        // Taking the tick away ends the typing in here, which must not bring it back.
        if enabled && response.changed() {
            change = Some(RowEdit::SetOwnBpm(Some(tempo)));
        }
    } else {
        // Keep the following length buttons in place for screen readers.
        ui.skip_ahead_auto_ids(1);
    }
    change
}

/// The length with its minus and plus buttons; returns the new length if one was pressed.
pub(super) fn length_buttons(ui: &mut egui::Ui, index: usize, length: usize) -> Option<usize> {
    let label = format!(
        "Repeats after {length} {}",
        if length == 1 { "step" } else { "steps" }
    );
    // The three parts are one group: if they do not fit in what is left of the
    // line, the whole group moves to the next line instead of being cut in two
    // (a lone "+" at the start of a line).
    let label_width = label_width(ui, &label);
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
