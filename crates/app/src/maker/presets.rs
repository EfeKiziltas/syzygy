//! The same kit browser in the editor and Sound Lab.

use eframe::egui::{self, Button, ComboBox, Id, InnerResponse, PopupCloseBehavior, RichText};
use syzygy_document::instrument::MadeSound;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_engine::{Articulation, Instrument, Part};

use crate::theme;
use crate::widgets::drop_down;

const SOUND_WIDTH: f32 = 154.0;
const FAMILY_WIDTH: f32 = 100.0;
// Keep Closed, Half-open and Open together, and each set of three
// ride or tom sounds on its own row.
const ROW_WIDTH: f32 = 3.0 * SOUND_WIDTH + 2.0 * theme::GRID;

// A narrow Sound Lab can scroll down the list, but never sideways.
// Leave space for the family column and the popup's frame.
fn row_width(ui: &egui::Ui) -> f32 {
    let frame = egui::Frame::popup(ui.style()).total_margin().sum().x;
    let available = ui.ctx().content_rect().width() - frame - FAMILY_WIDTH - theme::GRID;
    available.clamp(SOUND_WIDTH, ROW_WIDTH)
}

/// The sound buttons of one family. A row and either editor offer the
/// same strokes, in the same order, with the same accessible names.
pub fn kit_sound_list(
    ui: &mut egui::Ui,
    kit: &Kit,
    instrument: Instrument,
    current: Option<usize>,
) -> Option<Preset> {
    if instrument == Instrument::HiHat {
        ui.set_width(row_width(ui));
        let note = "All tracks share one hi-hat. Closing it cuts the wash. When strokes coincide the tighter one wins. MIDI sends both.";
        ui.add(egui::Label::new(RichText::new(note).small()).wrap());
    }
    let mut picked = None;
    ui.push_id(instrument, |ui| {
        grid(ui, kit.sounds(instrument).count(), |ui| {
            for preset in kit.presets(instrument) {
                let sound = preset.sound(kit);
                let name = sound.kit_label();
                if choice(ui, instrument, &name, current == Some(preset.variant())) {
                    picked = Some(preset);
                }
            }
        });
    });
    picked
}

fn grid(ui: &mut egui::Ui, count: usize, buttons: impl FnOnce(&mut egui::Ui)) {
    let width = if count > 4 {
        row_width(ui)
    } else {
        SOUND_WIDTH
    };
    ui.horizontal_wrapped(|ui| {
        ui.set_width(width);
        buttons(ui);
    });
}

fn choice(ui: &mut egui::Ui, instrument: Instrument, name: &str, selected: bool) -> bool {
    let button = Button::selectable(selected, name)
        .frame_when_inactive(true)
        .min_size(egui::vec2(SOUND_WIDTH, theme::CONTROL_HEIGHT))
        .wrap();
    ui.add(button)
        .accessible_name(format!("{instrument} · {name}"))
        .clicked()
}

/// Start with any sound in the open kit.
pub fn new_instrument_list(ui: &mut egui::Ui, kit: &Kit) -> InnerResponse<Option<Preset>> {
    let list = ComboBox::from_id_salt("new instrument").selected_text("New instrument");
    browse(
        ui,
        list,
        "New instrument",
        None,
        "presets",
        "Choose a sound for your new instrument",
        |ui, family| kit_sound_list(ui, kit, family, None),
    )
}

/// Add a new sound alongside the selected sound, keeping all its siblings.
pub(super) fn add_preset(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    current: Option<&MadeSound>,
    kit: &Kit,
) -> Option<Preset> {
    let list = ComboBox::from_id_salt(id.with("add preset"))
        .selected_text("Add from kit…")
        .width(132.0);
    browse(
        ui,
        list,
        &format!("{scope} add from kit"),
        current.and_then(|sound| sound.articulation),
        "presets",
        "Choose a new sound to add to this instrument.",
        |ui, family| kit_sound_list(ui, kit, family, None),
    )
    .inner
}

/// A preset is copied once. The button stays the same when the knobs turn.
pub(super) fn load_preset(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    sound: &MadeSound,
    kit: &Kit,
    set_note: bool,
) -> Option<Preset> {
    let what = if set_note { "preset" } else { "knobs" };
    let list = ComboBox::from_id_salt(id.with("preset"))
        .selected_text(format!("Load {what}…"))
        .width(132.0);
    let note = if !set_note {
        "Replace only the knobs of this sound."
    } else if sound.use_preset_name {
        "Load the preset name, stroke, knobs and MIDI note."
    } else {
        "Keep this name. Load the stroke, knobs and MIDI note."
    };
    browse(
        ui,
        list,
        &format!("{scope} load {what}"),
        sound.articulation,
        "presets",
        note,
        |ui, family| {
            let selected = kit.sounds(family).iter().position(|s| {
                s.design == sound.design
                    && (!set_note || (s.articulation == sound.articulation && s.key == sound.key))
            });
            kit_sound_list(ui, kit, family, selected)
        },
    )
    .inner
}

/// The playing technique controls the available limbs and how the hats
/// close. A new technique also sets its MIDI note, leaving the sound alone.
pub(super) fn stroke_picker(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    sound: &mut MadeSound,
    kit_family: Option<Instrument>,
) {
    let current = sound.articulation;
    let label = current.map_or_else(
        || "Other".to_owned(),
        |stroke| Part::from(stroke).label().into_owned(),
    );
    let list = ComboBox::from_id_salt(id.with("stroke"))
        .selected_text(label)
        .width(212.0);
    let name = format!("{scope} playing technique");
    ui.label("Played as");
    let picked = if let Some(instrument) = kit_family {
        drop_down(ui, list, &name, |ui| {
            strokes(ui, instrument, current).map(Some)
        })
    } else {
        browse(
            ui,
            list,
            &name,
            current,
            "strokes",
            "Changing technique sets the limbs, hi-hat closing and standard MIDI note.",
            |ui, family| {
                let stroke = strokes(ui, family, current);
                if ui
                    .selectable_label(current.is_none(), "Other (keep MIDI note)")
                    .clicked()
                {
                    Some(None)
                } else {
                    stroke.map(Some)
                }
            },
        )
    };
    if let Some(next) = picked.inner {
        sound.set_articulation(next);
    }
}

fn strokes(
    ui: &mut egui::Ui,
    instrument: Instrument,
    current: Option<Articulation>,
) -> Option<Articulation> {
    let available = Articulation::ALL
        .into_iter()
        .filter(|s| s.info().instrument == instrument);
    let mut picked = None;
    grid(ui, available.clone().count(), |ui| {
        for stroke in available {
            if choice(ui, instrument, stroke.info().label, Some(stroke) == current) {
                picked = Some(stroke);
            }
        }
    });
    picked
}

/// The same keyboard and pointer navigation for new sounds and strokes.
fn browse<T>(
    ui: &mut egui::Ui,
    list: ComboBox,
    name: &str,
    stroke: Option<Articulation>,
    kind: &str,
    note: &str,
    contents: impl FnOnce(&mut egui::Ui, Instrument) -> Option<T>,
) -> InnerResponse<Option<T>> {
    let list = list
        .height(340.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    drop_down(ui, list, name, |ui| {
        let start = stroke.map_or(Instrument::Kick, |s| s.info().instrument);
        let id = ui.scope_id().with((kind, start));
        let mut family = ui.data(|data| data.get_temp(id)).unwrap_or(start);
        ui.set_width(FAMILY_WIDTH + theme::GRID + row_width(ui));
        ui.label(RichText::new(note).small().weak());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(FAMILY_WIDTH);
                for instrument in Instrument::ALL {
                    let button = Button::selectable(family == instrument, instrument.name())
                        .min_size(egui::vec2(FAMILY_WIDTH, theme::CONTROL_HEIGHT));
                    if ui
                        .add(button)
                        .accessible_name(format!("{instrument} {kind}"))
                        .clicked()
                    {
                        family = instrument;
                        ui.data_mut(|data| data.insert_temp(id, family));
                    }
                }
            });
            // A queued press on a previous family must not pick the new
            // sound occupying the same place in the grid.
            ui.vertical(|ui| ui.push_id(family, |ui| contents(ui, family)).inner)
                .inner
        })
        .inner
    })
}
