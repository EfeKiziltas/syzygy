//! The same kit browser in the editor and Sound Lab.

use eframe::egui::{self, Button, ComboBox, Id, InnerResponse, PopupCloseBehavior, RichText};
use syzygy_document::instrument::MadeSound;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_engine::{Articulation, Instrument, Part};

use super::sound_menu;
use crate::focus::{Reminder, pass_to};
use crate::theme;
use crate::widgets::{drop_down, leave_list};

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
    ui.push_id(instrument, |ui| {
        let options = kit.presets(instrument).map(|p| {
            let name = p.sound(kit).kit_label();
            (p, name, current == Some(p.variant()))
        });
        grid(ui, instrument, kit.sounds(instrument).count(), options)
    })
    .inner
}

fn grid<T, L: AsRef<str>>(
    ui: &mut egui::Ui,
    instrument: Instrument,
    count: usize,
    options: impl Iterator<Item = (T, L, bool)>,
) -> Option<T> {
    let width = if count > 4 {
        row_width(ui)
    } else {
        SOUND_WIDTH
    };
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.set_width(width);
        let arrow = ui.input(|input| {
            use egui::{Key, Vec2};
            [
                (Key::ArrowDown, Vec2::DOWN),
                (Key::ArrowUp, Vec2::UP),
                (Key::ArrowLeft, Vec2::LEFT),
                (Key::ArrowRight, Vec2::RIGHT),
            ]
            .into_iter()
            .find_map(|(key, dir)| {
                (input.modifiers.is_none() && input.key_pressed(key)).then_some(dir)
            })
        });
        let mut cells = Vec::new();
        for (item, name, selected) in options {
            let name = name.as_ref();
            let button = Button::selectable(selected, name)
                .frame_when_inactive(true)
                .min_size(egui::vec2(SOUND_WIDTH, theme::CONTROL_HEIGHT))
                .wrap();
            let response = ui
                .add(button)
                .accessible_name(format!("{instrument} · {name}"));
            if response.clicked() {
                picked = Some(item);
            }
            if arrow.is_some() {
                cells.push(response);
            }
        }
        if let Some(direction) = arrow {
            move_in_grid(ui, &cells, direction);
        }
    });
    picked
}

/// Menus normally move Down to the next item in reading order. Follow
/// the actual wrapped rows instead. Leave the edges to the menu, so Down
/// from the last row can still reach Load WAV.
fn move_in_grid(ui: &egui::Ui, cells: &[egui::Response], direction: egui::Vec2) {
    let Some(here) = cells.iter().find(|r| r.has_focus()) else {
        return;
    };
    let distance = here.rect.size() * 0.5 + ui.spacing().item_spacing + egui::Vec2::splat(1.0);
    let target = here.rect.center() + direction * distance;
    if let Some(next) = cells.iter().find(|r| r.rect.contains(target)) {
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        next.request_focus();
        next.scroll_to_me(None);
    }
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
    let list = sound_menu(ui, id.with("add preset"))
        .selected_text("Add from kit…")
        .width(132.0);
    browse(
        ui,
        list,
        format!("{scope} add from kit"),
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
    let list = sound_menu(ui, id.with("preset"))
        .selected_text(format!("Load {what}…"))
        .width(132.0);
    let note = if !set_note {
        "Replace only the knobs of this sound."
    } else if sound.use_preset_name {
        "Load the preset name, stroke, knobs and MIDI note."
    } else {
        "Keep this name. Load the stroke, knobs and MIDI note."
    };
    let picked = browse(
        ui,
        list,
        format!("{scope} load {what}"),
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
    );
    // Loading retires the old sound's controls. Return the keyboard to
    // the same button on the new sound, without leaving focus for Undo.
    let focus = Reminder::new(id, "loaded preset");
    if focus.take(ui.ctx()) {
        pass_to(ui.ctx(), picked.response.id);
    }
    if picked.inner.is_some() && leave_list(ui, &picked.response) {
        focus.leave(ui.ctx());
    }
    picked.inner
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
    let list = sound_menu(ui, id.with("stroke"))
        .selected_text(label)
        .width(212.0);
    let name = format!("{scope} playing technique");
    ui.label("Played as");
    let picked = if let Some(instrument) = kit_family {
        drop_down(ui, list, name, |ui| {
            strokes(ui, instrument, current).map(Some)
        })
    } else {
        browse(
            ui,
            list,
            name,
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
    let count = available.clone().count();
    let options = available.map(|s| (s, s.info().label, Some(s) == current));
    grid(ui, instrument, count, options)
}

/// The same keyboard and pointer navigation for new sounds and strokes.
fn browse<T>(
    ui: &mut egui::Ui,
    list: ComboBox,
    name: impl Into<String>,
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
        // A family chosen while browsing belongs to this opening only,
        // even if the player leaves with Escape or clicks outside.
        let layer = ui.layer_id();
        if !ui.memory(|m| m.areas().visible_last_frame(&layer)) {
            ui.data_mut(|data| data.remove::<Instrument>(id));
        }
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
