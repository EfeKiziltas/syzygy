//! The same kit browser in the editor and Sound Lab.

use eframe::egui::{self, Button, ComboBox, Id, InnerResponse, PopupCloseBehavior, RichText};
use syzygy_document::instrument::MadeSound;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_engine::Instrument;

use crate::theme;
use crate::widgets::drop_down;

const SOUND_WIDTH: f32 = 154.0;
const FAMILY_WIDTH: f32 = 100.0;

/// The sound buttons of one family. A row and either editor offer the
/// same strokes, in the same order, with the same accessible names.
pub fn kit_sound_list(
    ui: &mut egui::Ui,
    kit: &Kit,
    instrument: Instrument,
    current: Option<usize>,
) -> Option<Preset> {
    let count = kit.sounds(instrument).count();
    let width = if count > 4 {
        2.0 * SOUND_WIDTH + theme::GRID
    } else {
        SOUND_WIDTH
    };
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.set_width(width);
        for preset in kit.presets(instrument) {
            let sound = preset.sound(kit);
            let name = sound.kit_label();
            let button = Button::selectable(current == Some(preset.variant()), name.as_ref())
                .frame_when_inactive(true)
                .min_size(egui::vec2(SOUND_WIDTH, theme::CONTROL_HEIGHT))
                .wrap();
            let label = format!("{instrument} · {name}");
            if ui.add(button).accessible_name(label).clicked() {
                picked = Some(preset);
            }
        }
    });
    picked
}

/// Start with any sound in the open kit.
pub fn new_instrument_list(ui: &mut egui::Ui, kit: &Kit) -> InnerResponse<Option<Preset>> {
    let list = ComboBox::from_id_salt("new instrument").selected_text("New instrument");
    browser(
        ui,
        list,
        "New instrument",
        kit,
        None,
        "Choose a sound for your new instrument",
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
    browser(
        ui,
        list,
        &format!("{scope} add from kit"),
        kit,
        current,
        "Choose a new sound to add to this instrument.",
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
    let list = ComboBox::from_id_salt(id.with("preset"))
        .selected_text("Load preset…")
        .width(132.0);
    let note = if set_note {
        "Load the stroke, knobs and MIDI note. Keep the sound name."
    } else {
        "Replace only the knobs of this sound."
    };
    browser(
        ui,
        list,
        &format!("{scope} load preset"),
        kit,
        Some(sound),
        note,
    )
    .inner
}

fn browser(
    ui: &mut egui::Ui,
    list: ComboBox,
    name: &str,
    kit: &Kit,
    current: Option<&MadeSound>,
    note: &str,
) -> InnerResponse<Option<Preset>> {
    let list = list
        .height(340.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    drop_down(ui, list, name, |ui| {
        let start = current
            .and_then(|s| s.articulation)
            .map_or(Instrument::Kick, |s| s.info().instrument);
        let id = ui.scope_id().with(("family", start));
        let mut family = ui.data(|data| data.get_temp(id)).unwrap_or(start);
        ui.set_width(FAMILY_WIDTH + 2.0 * SOUND_WIDTH + 2.0 * theme::GRID);
        ui.label(RichText::new(note).small().weak());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(FAMILY_WIDTH);
                for instrument in Instrument::ALL {
                    let button = Button::selectable(family == instrument, instrument.name())
                        .min_size(egui::vec2(FAMILY_WIDTH, theme::CONTROL_HEIGHT));
                    if ui
                        .add(button)
                        .accessible_name(format!("{instrument} presets"))
                        .clicked()
                    {
                        family = instrument;
                        ui.data_mut(|data| data.insert_temp(id, family));
                    }
                }
            });
            let selected = current.and_then(|sound| {
                kit.sounds(family)
                    .iter()
                    .position(|s| s.design == sound.design)
            });
            ui.vertical(|ui| kit_sound_list(ui, kit, family, selected))
                .inner
        })
        .inner
    })
}
