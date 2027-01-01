//! The panel that an instrument is made in: its name, its colour, its sounds, the
//! knobs of the chosen one and its MIDI export note.
//!
//! The window shows it under a track and the sound lab shows it as its main
//! part, so what one can do the other can too. It knows nothing of tracks or of
//! files to load, and it does not know which kinds of instrument there are: it
//! draws the knobs that a [`Design`] says it has.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{
    self, Align, Button, ComboBox, Id, Layout, RichText, Role, Sense, Slider, Stroke, TextEdit,
    WidgetInfo, emath::round_to_decimals, text_edit::TextEditState,
};
use syzygy_audio::{Design, Knob, Unit};
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_engine::{Instrument, PercussionKey};

use crate::focus::{Reminder, by_key, keep_button_focus};
use crate::theme;
use crate::widgets::{drop_down, paint_dot, paint_focus, problem_line, style_sliders};
use syzygy_document::files::display_name;
use syzygy_document::instrument::{MadeInstrument, MadeSound, Name, SoundId, SoundList, Tint};

/// The room for one knob, with its label in front. All the same, so that the
/// knobs stand in columns.
const KNOB_WIDTH: f32 = 268.0;
/// The room for the label of a knob.
const KNOB_LABEL_WIDTH: f32 = 84.0;
/// The length of a slider.
const KNOB_SLIDER_WIDTH: f32 = 110.0;
/// The size of a colour to click on.
const SWATCH: f32 = 24.0;
/// How long the keys have to rest before what they did to a knob counts, in
/// seconds. A held key repeats much faster than this.
const KEY_REST: f64 = 0.3;

mod draft_id;
pub use draft_id::DraftId;
mod presets;

use presets::load_preset;
pub use presets::{kit_sound_list, new_instrument_list};

/// What of an instrument the panel can change.
#[derive(Clone, Copy)]
pub enum Parts<'a> {
    /// Everything. The function says which names are taken by other instruments.
    All(&'a dyn Fn(&str) -> bool),
    /// Sound Lab can tune a kit slot and append new sounds. Existing slot
    /// names, techniques and notes are part of saved patterns.
    Kit {
        /// The instrument being edited, independent of the comparison sound.
        instrument: Instrument,
        /// How many slots already belong to saved patterns in this draft.
        saved: usize,
    },
}

/// What the panel says after one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct PanelOutput {
    /// What the action buttons below this panel were shown for.
    pub draft: DraftId,
    /// A preset took the place of this sound, so a simultaneous press
    /// on the old sound must not be used for it.
    pub loaded: bool,
    /// The instrument as it is now, if it was changed.
    pub made: Option<MadeInstrument>,
    /// What else was asked. It can come with a change, when a click ends one
    /// that a key was making: the change is made first.
    pub sound: Option<SoundEdit>,
}

/// What the user asked for that the list of sounds, or whoever plays one of
/// them, has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundEdit {
    /// The sound at this place is to be the one that is played.
    Choose(usize),
    /// One more sound, like the chosen one.
    Duplicate,
    /// Add and play a new sound from the open kit.
    AddPreset(Preset),
    /// The sound at this place is to go.
    Remove(usize),
}

impl SoundEdit {
    /// Apply a list edit and return the new selection. Choosing an existing
    /// sound leaves the shared instrument and its pending controls alone.
    pub fn apply(self, made: &mut Arc<MadeInstrument>, chosen: usize, kit: &Kit) -> usize {
        match self {
            Self::Choose(place) => place,
            Self::Duplicate => Arc::make_mut(made)
                .sounds
                .add_like(chosen)
                .unwrap_or(chosen),
            Self::AddPreset(preset) => Arc::make_mut(made)
                .sounds
                .add_copy(preset.sound(kit).clone())
                .unwrap_or(chosen),
            Self::Remove(place) => {
                let sounds = &mut Arc::make_mut(made).sounds;
                sounds.remove(place);
                chosen.min(sounds.last())
            }
        }
    }
}

/// What is being changed, between frames.
///
/// A slider that is being dragged changes only this, and so do the keys while
/// they are busy with one. The instrument itself changes when the slider is let go
/// of or the keys rest, since making its sound takes a while.
#[derive(Debug, Clone)]
struct Draft {
    /// The instrument it started from. When the window shows another one (it was
    /// undone, say), this draft is no longer about it.
    of: MadeInstrument,
    /// What it is now.
    made: MadeInstrument,
    /// The name field of the instrument.
    name: NameDraft,
    /// That of the chosen sound, even when a neighbour is removed.
    sound_name: Option<SoundNameDraft>,
    /// The last change of a knob by a key, until it counts.
    keyed: Option<Keyed>,
}

/// The text of a name field, which may not be a name yet.
#[derive(Debug, Clone)]
struct NameDraft {
    /// What is in the field.
    text: String,
    /// The name there was before anything was typed, which there is again while
    /// the text cannot be the name.
    before: Name,
}

/// Reverting an unfinished name must restore its link to the preset too.
#[derive(Debug, Clone)]
struct SoundNameDraft {
    slot: SoundId,
    field: NameDraft,
    followed_preset: bool,
}

/// The names that a name field cannot give.
struct Others<'a> {
    /// What has such a name, for the message.
    what: &'static str,
    /// Whether something else is called this.
    taken: &'a dyn Fn(&str) -> bool,
}

impl NameDraft {
    fn new(name: &Name) -> Self {
        Self {
            text: name.to_string(),
            before: name.clone(),
        }
    }

    /// The text as a name of what is called `now`, or why it cannot be.
    fn typed(&self, now: &Name, others: &Others<'_>) -> Result<Name, String> {
        let name = Name::new(&self.text).map_err(|problem| problem.to_string())?;
        // Its own name is not taken, even if another one has it from before.
        if name != *now && (others.taken)(name.as_str()) {
            return Err(format!("another {} is called {name}", others.what));
        }
        Ok(name)
    }
}

/// A change of a knob by a key.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Keyed {
    /// When it was, on egui's clock.
    at: f64,
    /// What had the keyboard. Once that is something else, no more will follow.
    focus: Option<Id>,
}

impl Keyed {
    /// How many seconds are left until the change counts, if any are.
    fn wait(self, now: f64, focus: Option<Id>) -> Option<f64> {
        let left = self.at + KEY_REST - now;
        (self.focus == focus && left > 0.0).then_some(left)
    }
}

impl Draft {
    // Take the draft out for this frame. Cloning it would copy every sound
    // and name twice, even while the user is only listening.
    fn resume(ctx: &egui::Context, id: Id, made: &MadeInstrument) -> Self {
        ctx.data_mut(|data| data.get_temp_mut_or_default::<Option<Self>>(id).take())
            .map_or_else(|| Self::new(made), |draft| draft.of_now(made))
    }

    fn leave(self, ctx: &egui::Context, id: Id) {
        ctx.data_mut(|data| *data.get_temp_mut_or_default(id) = Some(self));
    }

    fn new(made: &MadeInstrument) -> Self {
        Self {
            of: made.clone(),
            made: made.clone(),
            name: NameDraft::new(&made.name),
            sound_name: None,
            keyed: None,
        }
    }

    /// The draft for the instrument as it is now, `made`. When something else
    /// changed that meanwhile, only what is still being changed here is kept.
    fn of_now(self, made: &MadeInstrument) -> Self {
        if self.of == *made && self.of.sounds.same_sound_ids(&made.sounds) {
            return self;
        }
        let mut draft = Self::new(made);
        draft.made = made.with_changes(&self.of, &self.made);
        draft
    }

    /// A kit edit keeps the stroke used by saved patterns. Loading the
    /// current preset again must not make an untouched draft look edited.
    fn load(&mut self, place: usize, source: &MadeSound, parts: Parts<'_>) -> bool {
        let sound = self.made.sounds.get_mut(place);
        sound.design = source.design;
        if matches!(parts, Parts::All(_)) {
            sound.key = source.key;
            sound.articulation = source.articulation;
        }
        if sound == self.of.sounds.get(place) {
            return false;
        }
        self.made.sounds.mark_replaced(place);
        true
    }
}

/// Draws the controls for `made`, with the sound at `chosen` to change. `None`
/// says that what is heard is a file that is no sound of the instrument.
///
/// `scope` says whose controls they are ("Track 3") and names them for screen
/// readers. The sound lab passes its working kit so a saved edit is available
/// immediately, even before the next build.
pub fn instrument_maker(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    made: &Arc<MadeInstrument>,
    parts: Parts<'_>,
    chosen: Option<usize>,
    kit: &Kit,
) -> PanelOutput {
    let version = DraftId::of(ui.ctx(), made);
    let draft_id = id;
    let mut draft = Draft::resume(ui.ctx(), draft_id, made);
    let id = crate::focus::editor_id(ui, draft_id);
    // A queued click belongs to the instrument and sound that were on
    // screen, even when a picker or Undo changes them in the same frame.
    let chosen = chosen.map(|place| place.min(draft.made.sounds.last()));
    let first = draft.made.sounds.id(0);
    let mut sound = ui
        .push_id((first, ui.is_enabled()), |ui| {
            if let Parts::All(taken) = parts {
                let others = Others {
                    what: "instrument of this pattern",
                    taken,
                };
                ui.horizontal_wrapped(|ui| {
                    let field = NameField {
                        id: id.with(("name", first)),
                        label: "Name",
                        accessible: format!("{scope} instrument name"),
                    };
                    name_field(ui, field, &mut draft.name, &mut draft.made.name, &others);
                    tint_picker(ui, id, scope, &mut draft.made.tint);
                });
                name_problem(ui, &draft.name, &draft.made.name, &others);
            }
            let sounds = &draft.made.sounds;
            // Keep the single wrapping layout. A press on a slot or on Duplicate
            // must expire if the list changes or the source moves underneath it.
            let choices = (0..sounds.count())
                .fold(id.with(("sounds", chosen, version)), |key, place| {
                    key.with(sounds.id(place))
                });
            ui.scope_builder(egui::UiBuilder::new().scope_id(choices), |ui| {
                ui.horizontal_wrapped(|ui| sound_list(ui, id, scope, sounds, chosen, parts, kit))
                    .inner
            })
            .inner
        })
        .inner;
    let mut dragged = false;
    let mut turned = false;
    let mut loaded = false;
    if let Some(place) = chosen {
        let slot = draft.made.sounds.id(place);
        ui.push_id((slot, ui.is_enabled()), |ui| {
            let action = sound_controls(ui, (id, version), scope, &mut draft, place, kit, parts);
            let before = draft.made.sounds.get(place).file.is_some();
            (dragged, turned) = sound_body(ui, id, scope, &mut draft.made, place);
            let after = draft.made.sounds.get(place).file.is_some();
            // The buttons that go away when they are pressed.
            if matches!(action, Some(SoundAction::Remove)) || before != after {
                pass_to_chosen_sound(ui.ctx(), id);
            }
            match action {
                Some(SoundAction::Remove) => sound = sound.or(Some(SoundEdit::Remove(place))),
                Some(SoundAction::Load(preset)) => {
                    // Finish drawing the old controls before replacing their values.
                    // A queued slider edit must not turn a knob of the new preset.
                    loaded = draft.load(place, preset.sound(kit), parts);
                    sound = None;
                }
                None => {}
            }
            let sound = draft.made.sounds.get_mut(place);
            match parts {
                Parts::All(_) => {
                    ui.horizontal_wrapped(|ui| {
                        presets::stroke_picker(ui, id, scope, sound, None);
                        key_picker(ui, id, scope, &mut sound.key);
                    });
                }
                Parts::Kit {
                    instrument: family,
                    saved,
                } if place >= saved => {
                    ui.horizontal_wrapped(|ui| {
                        presets::stroke_picker(ui, id, scope, sound, Some(family));
                        ui.label(format!("MIDI {}", sound.key.number()));
                    });
                }
                Parts::Kit { .. } => {}
            }
        });
    } else {
        let note = "This track plays a WAV file of its own. Choose a sound to hear the instrument.";
        ui.label(RichText::new(note).weak());
    }
    let busy = keys_are_busy(ui, turned, &mut draft.keyed);
    // What else was asked for does not wait for the keys to rest.
    let held = !loaded && sound.is_none() && (dragged || busy);
    let changed = (!held && draft.made != **made).then(|| draft.made.clone());
    if let Some(changed) = &changed {
        draft.of = changed.clone();
    }
    draft.leave(ui.ctx(), draft_id);
    PanelOutput {
        draft: version,
        loaded,
        made: changed,
        sound,
    }
}

/// Keep the same menu within a panel when Undo restores another sound slot.
/// Match the button ID that egui builds from the combo box's salt.
fn sound_menu<'a>(ui: &egui::Ui, place: Id) -> ComboBox<'a> {
    let target = ui.make_persistent_id(egui::IdSalt::new(place));
    crate::focus::keep_focus(ui, place, target);
    ComboBox::from_id_salt(place)
}

/// That the keyboard is to go to the chosen sound of the panel `id`.
fn keyboard_to_sound(id: Id) -> Reminder {
    Reminder::new(id, "keyboard to the chosen sound")
}

/// Puts the keyboard on the chosen sound of the panel `id` when that is drawn
/// next, as the button that was pressed goes away; but not if that was pressed
/// with the mouse.
pub fn pass_to_chosen_sound(ctx: &egui::Context, id: Id) {
    if by_key(ctx) {
        keyboard_to_sound(id).leave(ctx);
    }
}

/// The sounds, side by side, and the two ways to add one.
fn sound_list(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    sounds: &SoundList,
    chosen: Option<usize>,
    parts: Parts<'_>,
    kit: &Kit,
) -> Option<SoundEdit> {
    let mut edit = None;
    ui.label("Sounds");
    for (place, sound) in sounds.iter().enumerate() {
        let selected = chosen == Some(place);
        let label = match parts {
            Parts::All(_) => std::borrow::Cow::Borrowed(sound.name.as_str()),
            Parts::Kit { .. } => sound.kit_label(),
        };
        let button = Button::selectable(selected, label.as_ref()).frame_when_inactive(true);
        keep_button_focus(ui, id.with(("sound", sounds.slot_id(place))));
        let response = ui.add(button);
        let name = format!("{scope} sound {label}");
        response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, selected, &name));
        if response.clicked() && !selected {
            edit = Some(SoundEdit::Choose(place));
        }
        if selected && ui.is_enabled() && keyboard_to_sound(id).take(ui.ctx()) {
            response.request_focus();
        }
    }
    let full = format!("An instrument has at most {} sounds", SoundList::MAX);
    let room = sounds.count() < SoundList::MAX;
    if matches!(parts, Parts::All(_)) {
        let current = chosen.map(|place| sounds.get(place));
        let add = ui.add_enabled_ui(room, |ui| presets::add_preset(ui, id, scope, current, kit));
        add.response.on_disabled_hover_text(&full);
        if let Some(preset) = add.inner {
            edit = Some(SoundEdit::AddPreset(preset));
        }
    }
    let can_duplicate = room && chosen.is_some();
    keep_button_focus(ui, id.with("duplicate"));
    if ui
        .add_enabled(can_duplicate, Button::new("Duplicate"))
        .on_hover_text("Make a copy of the chosen sound to change separately")
        .on_disabled_hover_text(full)
        .accessible_name(format!("{scope} duplicate sound"))
        .clicked()
    {
        edit = Some(SoundEdit::Duplicate);
    }
    if edit.is_some() {
        pass_to_chosen_sound(ui.ctx(), id);
    }
    edit
}

enum SoundAction {
    Load(Preset),
    Remove,
}

/// The name of the chosen sound, a preset for its knobs and the button
/// that removes it.
fn sound_controls(
    ui: &mut egui::Ui,
    (id, version): (Id, DraftId),
    scope: &str,
    draft: &mut Draft,
    place: usize,
    kit: &Kit,
    parts: Parts<'_>,
) -> Option<SoundAction> {
    if let Parts::Kit { saved, .. } = parts
        && place < saved
    {
        draft.sound_name = None;
        let sound = draft.made.sounds.get(place);
        return ui
            .horizontal_wrapped(|ui| {
                ui.label(format!(
                    "{} · MIDI {}",
                    sound.kit_label(),
                    sound.key.number()
                ));
                load_preset(ui, id, scope, sound, kit, false).map(SoundAction::Load)
            })
            .inner;
    }

    let sounds = &draft.made.sounds;
    let slot = sounds.id(place);
    let sound = sounds.get(place);
    let mut name = sound.name.clone();
    let mut edit_name = draft
        .sound_name
        .take()
        .filter(|edit| edit.slot == slot)
        .unwrap_or_else(|| SoundNameDraft {
            slot,
            field: NameDraft::new(&name),
            followed_preset: sound.use_preset_name,
        });
    let taken = |wanted: &str| {
        sounds
            .iter()
            .enumerate()
            .any(|(i, s)| i != place && s.name.as_str() == wanted)
    };
    let others = Others {
        what: "sound of this instrument",
        taken: &taken,
    };
    let all = matches!(parts, Parts::All(_));
    let mut edit = None;
    let mut load = None;
    ui.horizontal_wrapped(|ui| {
        let field = NameField {
            id: id.with(("sound name", slot)),
            label: "Sound name",
            accessible: format!("{scope} sound name"),
        };
        if name_field(ui, field, &mut edit_name.field, &mut name, &others) {
            edit_name.followed_preset = sound.use_preset_name;
        }
        if sound.file.is_none() {
            load = load_preset(ui, id, scope, sound, kit, all);
        }
        if sounds.count() > 1 {
            let remove = ui
                .push_id(version, |ui| {
                    keep_button_focus(ui, id.with("remove"));
                    ui.button("Remove this sound")
                })
                .inner
                .accessible_name(format!("{scope} remove the sound"));
            if remove.clicked() {
                edit = Some(SoundAction::Remove);
            }
        }
    });
    name_problem(ui, &edit_name.field, &name, &others);
    let follow = edit_name.followed_preset && (!all || name == edit_name.field.before);
    if let Some(preset) = load {
        edit = Some(SoundAction::Load(preset));
        let source = preset.sound(kit);
        if all && follow && edit_name.field.text == name.as_str() {
            name = Name::free(source.name.as_str(), taken);
            edit_name.field = NameDraft::new(&name);
        }
    }
    let sound = draft.made.sounds.get_mut(place);
    sound.name = name;
    sound.use_preset_name = follow;
    draft.sound_name = Some(edit_name);
    edit
}

/// What the chosen sound plays: its knobs, or its file. Returns whether a knob
/// is being dragged, and whether one was turned.
fn sound_body(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    made: &mut MadeInstrument,
    place: usize,
) -> (bool, bool) {
    let tint = made.tint;
    let sound = made.sounds.get_mut(place);
    if let Some(file) = &sound.file {
        if file_line(ui, id, scope, file) {
            sound.file = None;
        }
        return (false, false);
    }
    let before = sound.design;
    let dragged = knobs(ui, scope, tint, &mut sound.design);
    (dragged, sound.design != before)
}

/// The file that a sound plays. Returns whether the knobs are wanted instead.
fn file_line(ui: &mut egui::Ui, id: Id, scope: &str, file: &Path) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("Plays {}", display_name(file)));
        keep_button_focus(ui, id.with("use knobs"));
        ui.button("Use the knobs instead")
            .accessible_name(format!("{scope} use the knobs instead"))
            .clicked()
    })
    .inner
}

/// The knobs of a sound as sliders. Returns whether one is being dragged.
fn knobs(ui: &mut egui::Ui, scope: &str, tint: Tint, design: &mut Design) -> bool {
    ui.horizontal_wrapped(|ui| {
        let theme = theme::theme_of(ui);
        let accent = theme::instrument_accent(tint, theme);
        style_sliders(ui, theme, Some(accent));
        let mut dragged = false;
        for knob in design.knobs() {
            dragged |= knob_slider(ui, scope, knob);
        }
        dragged
    })
    .inner
}

/// Whether more presses of an arrow key on a knob may follow, so that its sound is
/// not made yet. `turned` says whether a knob was turned in this frame, by whatever
/// means. As soon as the user does something else, nothing is waited for: that
/// may be about the same instrument, or need the change, as Save does.
fn keys_are_busy(ui: &egui::Ui, turned: bool, keyed: &mut Option<Keyed>) -> bool {
    let focus = ui.memory(egui::Memory::focused);
    // A screen reader can press a button without moving the keyboard there, and the
    // mouse can take hold of a knob of the same instrument on another track.
    let (at, by_arrow, something_else) = ui.input(|input| {
        let by_arrow = input.events.iter().any(is_arrow);
        let mut events = input.events.iter();
        let by_reader = events.any(|event| matches!(event, egui::Event::AccessKitActionRequest(_)));
        let pressed = input.pointer.any_pressed();
        (input.time, by_arrow, by_reader || pressed)
    });
    // Only then is it a knob that has the keyboard. A click on Done takes that from
    // any other control too late for this panel, which is not drawn again.
    if turned && by_arrow {
        *keyed = Some(Keyed { at, focus });
    }
    let wait = keyed
        .filter(|keyed| keyed.focus.is_some() && !something_else)
        .and_then(|keyed| keyed.wait(at, focus));
    match wait {
        Some(left) => ui
            .ctx()
            .request_repaint_after(Duration::from_secs_f64(left)),
        None => *keyed = None,
    }
    wait.is_some()
}

/// Whether `event` is the press of an arrow key, or a repeat of it.
fn is_arrow(event: &egui::Event) -> bool {
    use egui::Key::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
    matches!(
        event,
        egui::Event::Key {
            key: ArrowDown | ArrowLeft | ArrowRight | ArrowUp,
            pressed: true,
            ..
        }
    )
}

/// What tells one name field from another.
struct NameField {
    id: Id,
    label: &'static str,
    accessible: String,
}

/// A name. Text that cannot be one is kept while it is being typed. The old name
/// stays meanwhile, which the field shows once it is left. Returns whether
/// this frame began a new edit.
fn name_field(
    ui: &mut egui::Ui,
    field: NameField,
    draft: &mut NameDraft,
    name: &mut Name,
    others: &Others<'_>,
) -> bool {
    let label = ui.label(field.label);
    let response = ui
        .add(
            TextEdit::singleline(&mut draft.text)
                .id(field.id)
                .interactive(ui.is_enabled())
                .char_limit(Name::MAX_LEN)
                .desired_width(112.0),
        )
        .labelled_by(label.id);
    let started = response.gained_focus();
    if started {
        draft.before = name.clone();
        // What was typed here before may have been the name of something else, so
        // an undo in the field must not bring it back.
        let mut state = TextEditState::load(ui.ctx(), field.id).unwrap_or_default();
        state.clear_undoer();
        state.store(ui.ctx(), field.id);
    }
    if response.changed() {
        let typed = draft.typed(name, others);
        *name = typed.unwrap_or_else(|_| draft.before.clone());
    }
    if response.lost_focus() {
        draft.text = name.to_string();
    }
    response.accessible_name(field.accessible);
    started
}

/// Says why the text in a name field is not the name, if it is not.
fn name_problem(ui: &mut egui::Ui, draft: &NameDraft, name: &Name, others: &Others<'_>) {
    problem_line(ui, draft.typed(name, others).err());
}

/// The colours, side by side, with a ring around the one it has.
fn tint_picker(ui: &mut egui::Ui, id: Id, scope: &str, tint: &mut Tint) {
    let theme = theme::theme_of(ui);
    ui.label("Colour");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for one in Tint::ALL {
            let size = egui::vec2(SWATCH, theme::CONTROL_HEIGHT);
            keep_button_focus(ui, id.with(("colour", one)));
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let chosen = *tint == one;
            let name = format!("{scope} colour {}", one.name().to_lowercase());
            response.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, &name));
            let colour = theme::instrument_accent(one, theme);
            paint_dot(ui.painter(), rect.center(), colour);
            if chosen {
                let ring = Stroke::new(1.5, ui.visuals().text_color());
                ui.painter().circle_stroke(rect.center(), 9.5, ring);
            }
            paint_focus(ui, &response, rect, 4.0);
            if response.on_hover_text(one.name()).clicked() {
                *tint = one;
            }
        }
    });
}

/// The key that MIDI files play it on, with the sound that General MIDI has there.
fn key_picker(ui: &mut egui::Ui, id: Id, scope: &str, key: &mut PercussionKey) {
    let text = |key: PercussionKey| format!("{} {}", key.number(), key.name());
    ui.label("MIDI export note");
    let list = sound_menu(ui, id.with("key"))
        .selected_text(text(*key))
        .width(160.0);
    let picked = drop_down(ui, list, format!("{scope} MIDI export note"), |ui| {
        let clicked = |one: &PercussionKey| ui.selectable_label(one == key, text(*one)).clicked();
        PercussionKey::all().filter(clicked).last()
    });
    picked
        .response
        .on_hover_text("What other music programs play when you export a MIDI file");
    *key = picked.inner.unwrap_or(*key);
}

/// One knob as a slider, with its label in front. Returns whether it is being dragged.
fn knob_slider(ui: &mut egui::Ui, scope: &str, knob: Knob<'_>) -> bool {
    let slot = egui::vec2(KNOB_WIDTH, theme::CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(slot, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(slot);
        let left = ui.cursor().left();
        ui.label(knob.label).on_hover_text(knob.help);
        ui.add_space((left + KNOB_LABEL_WIDTH - ui.cursor().left()).max(0.0));
        ui.spacing_mut().slider_width = KNOB_SLIDER_WIDTH;
        // The slider rounds what it shows. Only a turn may change the design, so
        // the number is rounded here first, to tell the two apart.
        let decimals = match knob.unit {
            Unit::Share | Unit::Seconds => 2,
            Unit::Hertz => 0,
        };
        let shown = round_to_decimals(*knob.value, decimals);
        let mut turned = shown;
        let slider = Slider::new(&mut turned, knob.range)
            .max_decimals(decimals)
            .update_while_editing(false)
            .trailing_fill(true)
            .handle_shape(egui::style::HandleShape::Circle);
        let slider = match knob.unit {
            Unit::Share => slider
                .custom_formatter(|share, _| format!("{:.0}%", share * 100.0))
                .custom_parser(percent),
            Unit::Hertz => slider.logarithmic(true).suffix(" Hz"),
            Unit::Seconds => slider.logarithmic(true).suffix(" s"),
        };
        let name = format!("{scope} {}", knob.label.to_lowercase());
        let response = crate::focus::slider(ui, slider)
            .on_hover_text(knob.help)
            .accessible_name(name);
        // A SetValue request from the last enabled frame can still arrive
        // while the lab is saving a snapshot of this instrument.
        if response.enabled() && (turned - shown).abs() > f64::EPSILON {
            *knob.value = turned;
        }
        response.dragged()
    })
    .inner
}

/// A typed percentage, with or without its sign, as a share of 1.
fn percent(text: &str) -> Option<f64> {
    let number: f64 = text.trim().trim_end_matches('%').trim().parse().ok()?;
    Some(number / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use egui_kittest::{Harness, HarnessBuilder};
    use syzygy_document::fixtures::shaker;
    use syzygy_document::instrument::NameError;
    use syzygy_engine::Instrument;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A window with only the panel in it, which does what the panel says.
    struct Bench {
        made: Arc<MadeInstrument>,
        parts: Parts<'static>,
        kit: Kit,
        /// The chosen sound; `None` for a track with a file of its own.
        chosen: Option<usize>,
        /// How many times the instrument changed.
        changes: usize,
        /// Everything else that was asked for.
        asked: Vec<SoundEdit>,
    }

    /// Where the knobs of the first sound stand.
    fn design(harness: &Harness<'static, Bench>) -> Design {
        harness.state().made.sounds.get(0).design
    }

    fn theme_of(harness: &Harness<'static, Bench>) -> egui::Theme {
        harness.ctx.theme()
    }

    fn bench(made: MadeInstrument) -> Harness<'static, Bench> {
        bench_with(Harness::builder(), made)
    }

    fn bench_with(builder: HarnessBuilder<Bench>, made: MadeInstrument) -> Harness<'static, Bench> {
        builder.with_size([900.0, 400.0]).build_ui_state(
            |ui, bench: &mut Bench| {
                let id = Id::NULL.with("maker");
                let (made, chosen) = (&bench.made, bench.chosen);
                let output = instrument_maker(ui, id, "Lab", made, bench.parts, chosen, &bench.kit);
                if let Some(made) = output.made {
                    let finished = Arc::new(made);
                    DraftId::finish_press(ui.ctx(), &finished);
                    bench.made = finished;
                    bench.changes += 1;
                }
                // What a track does: the change first, then the sounds.
                if let Some(edit) = output.sound {
                    bench.asked.push(edit);
                    let place = bench.chosen.unwrap_or(0);
                    bench.chosen = Some(edit.apply(&mut bench.made, place, &bench.kit));
                }
            },
            Bench {
                made: Arc::new(made),
                parts: Parts::All(&|name| name == "Maraca"),
                kit: Kit::shipped().clone(),
                chosen: Some(0),
                changes: 0,
                asked: Vec::new(),
            },
        )
    }

    #[test]
    fn idle_frames_do_not_copy_the_instrument_in_and_out_of_the_draft() -> TestResult {
        let mut made = shaker()?;
        while made.sounds.add_like(0).is_some() {}
        let ctx = egui::Context::default();
        let id = Id::NULL.with("draft");
        Draft::new(&made).leave(&ctx, id);
        let measured = allocation_counter::measure(|| {
            Draft::resume(&ctx, id, &made).leave(&ctx, id);
        });
        assert_eq!((measured.count_total, measured.bytes_total), (0, 0));
        Ok(())
    }

    #[test]
    fn showing_an_instrument_does_not_change_it() -> TestResult {
        let mut made = shaker()?;
        for start in Instrument::ALL {
            let design = &mut made.sounds.get_mut(0).design;
            *design = Kit::shipped().start(start);
            // Finer than a slider shows.
            for knob in design.knobs() {
                *knob.value = knob.range.start() + (knob.range.end() - knob.range.start()) / 3.0;
            }
            let mut harness = bench(made.clone());
            harness.run();
            assert_eq!(harness.state().changes, 0);
            assert_eq!(*harness.state().made, made);
        }
        Ok(())
    }

    #[test]
    fn of_an_instrument_of_the_kit_only_the_sounds_can_be_changed() -> TestResult {
        let mut harness = bench(shaker()?);
        let labels = [
            "Lab instrument name",
            "Lab colour brown",
            "Lab MIDI export note",
            "Lab sound name",
            "Lab duplicate sound",
            "Lab stick",
        ];
        let shown = |harness: &Harness<'static, Bench>| {
            labels.map(|label| harness.query_all_by_label(label).next().is_some())
        };
        assert_eq!(shown(&harness), [true; 6]);
        harness.state_mut().parts = Parts::Kit {
            instrument: Instrument::HiHat,
            saved: 1,
        };
        harness.run();
        assert_eq!(shown(&harness), [false, false, false, false, true, true]);
        Ok(())
    }

    #[test]
    fn a_longer_kit_on_disk_does_not_lock_a_sound_still_being_drafted() -> TestResult {
        let mut ride = shaker()?;
        ride.sounds = Kit::default().sounds(Instrument::Ride).clone();
        let chosen = ride.sounds.add_like(0).ok_or("no second slot")?;
        let mut harness = bench(ride);
        harness.state_mut().chosen = Some(chosen);
        harness.state_mut().parts = Parts::Kit {
            instrument: Instrument::Ride,
            saved: 1,
        };
        harness.run();
        harness.get_by_label("Lab sound name");
        harness.get_by_label("Lab playing technique");
        click(&mut harness, "Lab remove the sound");
        assert_eq!(harness.state().made.sounds.count(), 1);
        Ok(())
    }

    #[test]
    fn existing_kit_slots_only_take_knobs_and_new_slots_choose_a_matching_stroke() -> TestResult {
        let kit = Kit::shipped();
        let mut ride = shaker()?;
        ride.sounds = kit.sounds(Instrument::Ride).clone();
        let mut harness = bench(ride);
        harness.state_mut().parts = Parts::Kit {
            instrument: Instrument::Ride,
            saved: kit.sounds(Instrument::Ride).count(),
        };
        harness.run();
        for field in [
            "sound name",
            "remove the sound",
            "playing technique",
            "add from kit",
        ] {
            assert!(
                harness.query_by_label(&format!("Lab {field}")).is_none(),
                "{field}"
            );
        }
        assert_eq!(
            harness
                .get_by_label("Lab load knobs")
                .accesskit_node()
                .value()
                .as_deref(),
            Some("Load knobs…")
        );
        click(&mut harness, "Lab load knobs");
        click(&mut harness, "Kick presets");
        click(&mut harness, "Kick · Deep");
        let mut expected = kit.sounds(Instrument::Ride).get(0).clone();
        expected.design = kit.start(Instrument::Kick);
        assert_eq!(harness.state().made.sounds.get(0), &expected);

        click(&mut harness, "Lab duplicate sound");
        harness.get_by_label("Lab sound name");
        click(&mut harness, "Lab playing technique");
        assert!(harness.query_by_label("Hi-hat strokes").is_none());
        click(&mut harness, "Ride · Bell");
        let added = harness.state().made.sounds.iter().last().ok_or("no copy")?;
        assert_eq!(added.key.number(), 53);
        assert_eq!(
            added.articulation,
            Some(syzygy_engine::Articulation::RideBell)
        );
        // A new kit slot can still be renamed and reassigned. Loading
        // another drum's knobs must keep those choices just as a saved slot does.
        let mut expected = added.clone();
        expected.design = kit.sounds(Instrument::Kick).get(1).design;
        click(&mut harness, "Lab load knobs");
        click(&mut harness, "Kick presets");
        click(&mut harness, "Kick · Punchy");
        assert_eq!(harness.state().made.sounds.iter().last(), Some(&expected));
        click(&mut harness, "Lab remove the sound");
        assert_eq!(
            harness.state().made.sounds.count(),
            kit.sounds(Instrument::Ride).count()
        );
        Ok(())
    }

    #[test]
    fn a_slider_changes_the_sound_once_when_it_is_let_go_of() -> TestResult {
        let mut harness = bench(shaker()?);
        let rect = harness.get_by_label("Lab stick").rect();
        let from = rect.left_center() + egui::vec2(12.0, 0.0);
        harness.drag_at(from);
        harness.run();
        for step in 1_u8..=4 {
            harness.hover_at(from + egui::vec2(10.0 * f32::from(step), 0.0));
            harness.run();
        }
        assert_eq!(harness.state().changes, 0);
        harness.drop_at(from + egui::vec2(40.0, 0.0));
        harness.run();
        assert_eq!(harness.state().changes, 1);
        assert_ne!(design(&harness), shaker()?.sounds.get(0).design);
        assert_eq!(harness.state().made.name, shaker()?.name);
        Ok(())
    }

    /// Puts the keyboard on the slider for `knob`, and not on its number.
    fn focus_slider(harness: &mut Harness<'static, Bench>, knob: &str) {
        harness
            .get_by(|node| node.role() == Role::Slider && node.label().as_deref() == Some(knob))
            .focus();
        // Only in the frame after does egui leave the arrow keys to the slider.
        harness.run_steps(2);
    }

    /// A window that draws 60 frames a second, in which the right arrow has just
    /// moved the stick slider this many times, as a held key does.
    fn after_held_arrow(presses: usize) -> Result<Harness<'static, Bench>, NameError> {
        let builder = Harness::builder().with_step_dt(1.0 / 60.0);
        let mut harness = bench_with(builder, shaker()?);
        focus_slider(&mut harness, "Lab stick");
        for _ in 0..presses {
            harness.key_press(egui::Key::ArrowRight);
            harness.step();
        }
        Ok(harness)
    }

    #[test]
    fn a_held_key_changes_the_sound_once_when_it_rests() -> TestResult {
        // Together they take longer than the keys have to rest.
        let mut harness = after_held_arrow(20)?;
        assert_eq!(harness.state().changes, 0);
        harness.run_steps(30);
        assert_eq!(harness.state().changes, 1);
        assert_ne!(design(&harness), shaker()?.sounds.get(0).design);
        // It is over: nothing comes after it.
        harness.run_steps(30);
        assert_eq!(harness.state().changes, 1);
        Ok(())
    }

    #[test]
    fn what_the_keys_did_counts_at_once_when_the_slider_is_left() -> TestResult {
        let mut harness = after_held_arrow(3)?;
        assert_eq!(harness.state().changes, 0);
        focus_slider(&mut harness, "Lab ping");
        assert_eq!(harness.state().changes, 1);
        Ok(())
    }

    #[test]
    fn keys_wait_only_for_the_control_they_are_on() {
        let on = Some(Id::NULL.with("on"));
        let keyed = Keyed { at: 5.0, focus: on };
        assert!(keyed.wait(5.0, on).is_some());
        assert_eq!(keyed.wait(5.0, None), None);
        assert_eq!(keyed.wait(5.0 + KEY_REST, on), None);
    }

    #[test]
    fn the_knobs_go_back_when_the_instrument_does() -> TestResult {
        let mut harness = bench(shaker()?);
        harness.get_by_label("Lab colour brown").click();
        harness.run();
        assert_eq!(harness.state().made.tint, Tint::Brown);
        // As Undo does.
        harness.state_mut().made = Arc::new(shaker()?);
        harness.run();
        assert_eq!(*harness.state().made, shaker()?);
        assert_eq!(harness.state().changes, 1);
        Ok(())
    }

    #[test]
    fn only_a_text_that_can_be_a_name_becomes_one() -> TestResult {
        let mut harness = bench(shaker()?);
        let field = harness.get_by_label("Lab instrument name");
        field.focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.key_press(egui::Key::Backspace);
        harness.run();
        assert_eq!(harness.state().made.name.as_str(), "Shaker");
        assert!(harness.query_by_label("a name is needed").is_some());
        harness
            .get_by_label("Lab instrument name")
            .type_text("Egg ");
        harness.run();
        assert_eq!(harness.state().made.name.as_str(), "Egg");
        assert!(harness.query_by_label("a name is needed").is_none());
        // The space stays while more may follow, and is gone afterwards.
        let text = |harness: &Harness<'_, Bench>| {
            let field = harness.get_by_label("Lab instrument name");
            field.accesskit_node().value()
        };
        assert_eq!(text(&harness).as_deref(), Some("Egg "));
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(text(&harness).as_deref(), Some("Egg"));
        Ok(())
    }

    /// Goes into the name field and takes `letters` off its end.
    fn erase(harness: &mut Harness<'static, Bench>, field: &str, letters: usize) {
        harness.get_by_label(field).focus();
        harness.run();
        harness.key_press(egui::Key::End);
        for _ in 0..letters {
            harness.key_press(egui::Key::Backspace);
            harness.run();
        }
    }

    #[test]
    fn a_name_that_is_erased_and_left_is_the_old_one_again() -> TestResult {
        let mut harness = bench(shaker()?);
        erase(&mut harness, "Lab instrument name", "Shaker".len());
        // Already now, in case the pattern is saved at this moment.
        assert_eq!(harness.state().made.name.as_str(), "Shaker");
        harness.key_press(egui::Key::Enter);
        harness.run();
        let field = harness.get_by_label("Lab instrument name");
        assert_eq!(field.accesskit_node().value().as_deref(), Some("Shaker"));
        assert_eq!(*harness.state().made, shaker()?);
        Ok(())
    }

    #[test]
    fn a_name_that_another_instrument_has_is_not_given() -> TestResult {
        let mut made = shaker()?;
        made.name = Name::new("Maraca 2")?;
        let mut harness = bench(made);
        let problem = "another instrument of this pattern is called Maraca";
        erase(&mut harness, "Lab instrument name", 1);
        assert_eq!(harness.state().made.name.as_str(), "Maraca 2");
        assert!(harness.query_by_label(problem).is_some());
        harness.get_by_label("Lab instrument name").type_text("B");
        harness.run();
        assert_eq!(harness.state().made.name.as_str(), "Maraca B");
        assert!(harness.query_by_label(problem).is_none());
        Ok(())
    }

    #[test]
    fn a_name_that_two_instruments_have_from_before_is_no_mistake() -> TestResult {
        let mut made = shaker()?;
        made.name = Name::new("Maraca")?;
        let mut harness = bench(made);
        harness.run();
        let problem = "another instrument of this pattern is called Maraca";
        assert!(harness.query_by_label(problem).is_none());
        Ok(())
    }

    #[test]
    fn the_note_and_the_start_come_from_lists() -> TestResult {
        let mut harness = bench(shaker()?);
        harness.get_by_label("Lab MIDI export note").click();
        harness.run();
        harness.get_by_label("36 Bass Drum 1").click();
        harness.run();
        assert_eq!(harness.state().made.sounds.get(0).key.number(), 36);
        harness.get_by_label("Lab load preset").click();
        harness.run();
        click(&mut harness, "Tom presets");
        harness.get_by_label("Tom · Low · Centre").click();
        harness.run();
        let made = &harness.state().made;
        assert_eq!(
            made.sounds.get(0).design,
            Kit::shipped().start(Instrument::Tom)
        );
        // With its only sound, the note is the one of what it starts from.
        assert_eq!(
            (made.name.as_str(), made.sounds.get(0).key.number()),
            ("Shaker", 45)
        );
        // Its knobs are those of a drum now.
        assert!(harness.query_by_label("Lab snare wires").is_some());
        assert!(harness.query_by_label("Lab wash").is_none());
        Ok(())
    }

    #[test]
    fn a_wav_can_change_stroke_without_losing_its_name_file_or_knobs() -> TestResult {
        use syzygy_engine::Articulation::{HatPedal, RideBell};
        let mut made = two_sounds()?;
        let original = made.sounds.get(1).clone();
        let first = made.sounds.get_mut(0);
        first.file = Some("/music/a.wav".into());
        let mut expected = first.clone();
        let mut harness = bench(made);
        for (family, label, stroke) in [("Ride", "Bell", RideBell), ("Hi-hat", "Pedal", HatPedal)] {
            click(&mut harness, "Lab playing technique");
            click(&mut harness, &format!("{family} strokes"));
            click(&mut harness, &format!("{family} · {label}"));
            expected.articulation = Some(stroke);
            expected.key = stroke.info().key;
            let sounds = &harness.state().made.sounds;
            assert_eq!(sounds.get(0), &expected);
            assert_eq!(sounds.get(1), &original);
        }
        click(&mut harness, "Lab MIDI export note");
        click(&mut harness, "36 Bass Drum 1");
        for choice in ["Hi-hat · Pedal", "Other (keep MIDI note)"] {
            click(&mut harness, "Lab playing technique");
            click(&mut harness, choice);
            assert_eq!(harness.state().made.sounds.get(0).key.number(), 36);
        }
        assert_eq!(harness.state().made.sounds.get(0).articulation, None);
        Ok(())
    }

    #[test]
    fn adding_from_the_open_kit_keeps_every_existing_sound() -> TestResult {
        let mut harness = bench(two_sounds()?);
        let original = harness.state().made.clone();
        let kit = Kit::default();
        let expected = kit.sounds(Instrument::Ride).get(0).clone();
        harness.state_mut().kit = kit;
        for place in [2, 3] {
            click(&mut harness, "Lab add from kit");
            click(&mut harness, "Ride presets");
            click(&mut harness, "Ride · Bow · Main");
            assert_eq!(harness.state().chosen, Some(place));
        }
        let sounds = &harness.state().made.sounds;
        assert!(sounds.iter().take(2).eq(original.sounds.iter()));
        assert_eq!(sounds.get(2), &expected);
        assert_eq!(sounds.get(3).name.as_str(), "Main 2");
        assert_eq!(sounds.get(3).design, expected.design);
        Ok(())
    }

    #[test]
    fn the_panel_takes_its_presets_from_the_open_kit() -> TestResult {
        let mut harness = bench(shaker()?);
        let kit = Kit::default();
        let expected = kit.sounds(Instrument::Ride).get(0).design;
        assert_ne!(expected, Kit::shipped().start(Instrument::Ride));
        harness.state_mut().kit = kit;
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Ride presets");
        click(&mut harness, "Ride · Bow · Main");
        assert_eq!(design(&harness), expected);
        Ok(())
    }

    #[test]
    fn loading_one_sound_changes_only_its_own_stroke_and_note() -> TestResult {
        let mut harness = bench(two_sounds()?);
        let other = harness.state().made.sounds.get(1).clone();
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Kick · Deep");
        assert_eq!(design(&harness), Kit::shipped().start(Instrument::Kick));
        let sounds = &harness.state().made.sounds;
        assert_eq!(sounds.get(0).key.number(), 36);
        assert_eq!(sounds.get(0).name.as_str(), "Dry");
        assert_eq!(
            sounds.get(0).articulation,
            Some(syzygy_engine::Articulation::Kick)
        );
        assert_eq!(sounds.get(1), &other);
        Ok(())
    }

    #[test]
    fn a_numbered_kit_name_follows_the_preset_on_just_that_sound() -> TestResult {
        let kit = Kit::shipped();
        let open = kit
            .preset(syzygy_engine::Articulation::HatBowOpen)
            .ok_or("no Open")?;
        for add in ["Lab duplicate sound", "Lab add from kit"] {
            let mut harness = bench(MadeInstrument::from_preset(kit, open, &[], &|_| false));
            click(&mut harness, add);
            if add == "Lab add from kit" {
                click(&mut harness, "Hi-hat · Bow · Open");
            }
            assert_eq!(names(&harness), ["Open", "Open 2"]);
            click(&mut harness, "Lab load preset");
            click(&mut harness, "Hi-hat · Bow · Closed");
            assert_eq!(names(&harness), ["Open", "Closed"]);
            click(&mut harness, "Lab load preset");
            click(&mut harness, "Hi-hat · Bow · Open");
            assert_eq!(names(&harness), ["Open", "Open 2"]);
        }
        Ok(())
    }

    fn name_sound(harness: &mut Harness<'static, Bench>, name: &str) {
        harness.get_by_label("Lab sound name").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run();
        harness.get_by_label("Lab sound name").type_text(name);
        harness.key_press(egui::Key::Enter);
        harness.run();
    }

    #[test]
    fn abandoning_a_rename_preserves_whether_the_sound_follows_the_preset() -> TestResult {
        let kit = Kit::shipped();
        let start = kit
            .preset(syzygy_engine::Articulation::HatBowOpen)
            .ok_or("no Open")?;
        for (original, loaded) in [("Open", "Chick"), ("My hats", "My hats")] {
            let mut harness = bench(MadeInstrument::from_preset(kit, start, &[], &|_| false));
            if original != "Open" {
                name_sound(&mut harness, original);
            }
            let before = Arc::clone(&harness.state().made);
            erase(&mut harness, "Lab sound name", original.len());
            harness.key_press(egui::Key::Enter);
            harness.run();
            assert_eq!(names(&harness), [original]);
            assert_eq!(harness.state().made, before);
            click(&mut harness, "Lab load preset");
            click(&mut harness, "Hi-hat · Pedal · Chick");
            assert_eq!(names(&harness), [loaded]);
        }
        Ok(())
    }

    #[test]
    fn a_personal_name_that_matches_a_kit_sound_survives_a_load() {
        let kit = Kit::shipped();
        let start = Preset::first(Instrument::Ride);
        let mut harness = bench(MadeInstrument::from_preset(kit, start, &[], &|_| false));
        name_sound(&mut harness, "Dark");
        assert_eq!(names(&harness), ["Dark"]);
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Ride · Bell · Ping");
        assert_eq!(harness.state().made.sounds.get(0).key.number(), 53);
        assert_eq!(names(&harness), ["Dark"]);
    }

    #[test]
    fn loading_a_preset_updates_the_kit_name_after_tuning_but_keeps_a_personal_name() -> TestResult
    {
        let kit = Kit::shipped();
        let start = kit
            .preset(syzygy_engine::Articulation::HatBowOpen)
            .ok_or("no Open")?;
        for (original, expected) in [("Open", "Closed"), ("My hats", "My hats")] {
            let mut harness = bench(MadeInstrument::from_preset(kit, start, &[], &|_| false));
            if original != "Open" {
                name_sound(&mut harness, original);
            }
            focus_slider(&mut harness, "Lab level");
            harness.key_press(egui::Key::ArrowLeft);
            harness.run_steps(60);
            assert_ne!(design(&harness), start.sound(kit).design);
            click(&mut harness, "Lab load preset");
            click(&mut harness, "Hi-hat · Bow · Closed");
            let sound = harness.state().made.sounds.get(0);
            assert_eq!(sound.key.number(), 42);
            assert_eq!(sound.name.as_str(), expected);
        }
        Ok(())
    }

    #[test]
    fn the_preset_mark_includes_the_stroke_and_midi_note() -> TestResult {
        use syzygy_engine::Articulation::{Kick, RideBow, RideEdge};
        let kit = Kit::shipped();
        let start = kit.preset(RideBow).ok_or("no Bow")?;
        for (stroke, key) in [(RideEdge, RideBow), (RideBow, Kick)] {
            let mut made = MadeInstrument::from_preset(kit, start, &[], &|_| false);
            let sound = made.sounds.get_mut(0);
            sound.articulation = Some(stroke);
            sound.key = key.info().key;
            let mut harness = bench(made);
            click(&mut harness, "Lab load preset");
            assert_eq!(
                harness
                    .get_by_label("Ride · Bow · Bright")
                    .accesskit_node()
                    .toggled(),
                Some(egui::accesskit::Toggled::False)
            );
        }
        Ok(())
    }

    #[test]
    fn every_preset_loads_its_knobs_and_the_mark_leaves_when_one_turns() -> TestResult {
        let mut harness = bench(shaker()?);
        let marked = |harness: &Harness<'static, Bench>, name: &str| {
            harness.get_by_label(name).accesskit_node().toggled()
                == Some(egui::accesskit::Toggled::True)
        };
        let open = |harness: &mut Harness<'static, Bench>| {
            let list = harness.get_by_label("Lab load preset");
            assert_eq!(
                list.accesskit_node().value().as_deref(),
                Some("Load preset…")
            );
            list.click();
            harness.run();
        };
        for instrument in Instrument::ALL {
            for sound in Kit::shipped().sounds(instrument).iter() {
                let name = format!("{instrument} · {}", sound.kit_label());
                open(&mut harness);
                click(&mut harness, &format!("{instrument} presets"));
                click(&mut harness, &name);
                assert_eq!(design(&harness), sound.design, "{name}");
                assert_eq!(harness.state().made.sounds.get(0).key, sound.key);
                open(&mut harness);
                assert!(marked(&harness, &name), "{name}");
                click(&mut harness, "Lab load preset");
            }
        }
        open(&mut harness);
        click(&mut harness, "Tom presets");
        click(&mut harness, "Tom · High · Edge");
        focus_slider(&mut harness, "Lab length");
        harness.key_press(egui::Key::ArrowRight);
        harness.run_steps(60);
        open(&mut harness);
        assert!(!marked(&harness, "Tom · High · Edge"));
        Ok(())
    }

    #[test]
    fn the_coloured_part_of_a_slider_ends_at_its_handle() -> TestResult {
        let mut harness = bench(shaker()?);
        theme::install(&harness.ctx);
        harness.run();
        let accent = theme::instrument_accent(Tint::Sand, theme_of(&harness));
        // The number of the slider, which is right after its rail.
        let number = harness.get_by_label("Lab ring").rect();
        let filled: Vec<f32> = harness
            .output()
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == accent => Some(rect.rect),
                _ => None,
            })
            .filter(|rect| number.y_range().contains(rect.center().y))
            .filter(|rect| (0.0..KNOB_WIDTH / 2.0).contains(&(number.left() - rect.left())))
            .map(|rect| rect.width())
            .collect();
        // This knob stands at its lowest.
        assert_eq!(filled.len(), 1);
        assert!(filled.iter().all(|width| *width < 30.0), "{filled:?}");
        Ok(())
    }

    /// The shaker with a second sound, a tom, and the first one chosen.
    fn two_sounds() -> Result<MadeInstrument, NameError> {
        let mut made = shaker()?;
        made.sounds.add_like(0);
        made.sounds.get_mut(1).design = Kit::shipped().start(Instrument::Tom);
        Ok(made)
    }

    fn click(harness: &mut Harness<'static, Bench>, label: &str) {
        harness.get_by_label(label).click();
        harness.run();
    }

    fn names(harness: &Harness<'static, Bench>) -> Vec<String> {
        let sounds = harness.state().made.sounds.iter();
        sounds.map(|sound| sound.name.to_string()).collect()
    }

    #[test]
    fn a_sound_is_chosen_added_and_removed() -> TestResult {
        let mut harness = bench(shaker()?);
        // The only one cannot go.
        assert!(harness.query_by_label("Lab remove the sound").is_none());
        click(&mut harness, "Lab duplicate sound");
        assert_eq!(names(&harness), ["Dry", "Dry 2"]);
        assert_eq!(harness.state().chosen, Some(1));
        // A click on the chosen one asks for nothing.
        click(&mut harness, "Lab sound Dry 2");
        click(&mut harness, "Lab sound Dry");
        click(&mut harness, "Lab remove the sound");
        assert_eq!(
            harness.state().asked,
            [
                SoundEdit::Duplicate,
                SoundEdit::Choose(0),
                SoundEdit::Remove(0)
            ]
        );
        assert_eq!(names(&harness), ["Dry 2"]);
        assert_eq!(harness.state().changes, 0);
        Ok(())
    }

    #[test]
    fn there_is_no_more_room_after_the_last_sound() -> TestResult {
        let mut made = shaker()?;
        while made.sounds.add_like(0).is_some() {}
        let mut harness = bench(made);
        assert!(
            harness
                .get_by_label("Lab add from kit")
                .accesskit_node()
                .is_disabled()
        );
        let button = harness.get_by_label("Lab duplicate sound");
        assert!(button.accesskit_node().is_disabled());
        button.hover();
        // The help waits a moment before it shows.
        harness.run_steps(8);
        harness.get_by_label_contains("at most 16 sounds");
        Ok(())
    }

    #[test]
    fn the_knobs_are_those_of_the_chosen_sound() -> TestResult {
        let mut harness = bench(two_sounds()?);
        assert!(harness.query_by_label("Lab wash").is_some());
        click(&mut harness, "Lab sound Dry 2");
        assert!(harness.query_by_label("Lab snare wires").is_some());
        assert!(harness.query_by_label("Lab wash").is_none());
        // Starting again changes that sound only.
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Kick · Deep");
        assert_eq!(design(&harness), shaker()?.sounds.get(0).design);
        let second = harness.state().made.sounds.get(1).design;
        assert_eq!(second, Kit::shipped().start(Instrument::Kick));
        Ok(())
    }

    #[test]
    fn what_the_keys_did_stays_with_its_sound_when_another_is_chosen() -> TestResult {
        for button in ["Lab sound Dry 2", "Lab duplicate sound"] {
            let builder = Harness::builder().with_step_dt(1.0 / 60.0);
            let mut harness = bench_with(builder, two_sounds()?);
            focus_slider(&mut harness, "Lab stick");
            harness.key_press(egui::Key::ArrowRight);
            harness.step();
            assert_eq!(harness.state().changes, 0);
            harness.get_by_label(button).click();
            harness.run_steps(30);
            assert_eq!(harness.state().changes, 1, "{button}");
            assert_ne!(design(&harness), shaker()?.sounds.get(0).design);
            let second = harness.state().made.sounds.get(1).design;
            assert_eq!(second, Kit::shipped().start(Instrument::Tom), "{button}");
        }
        Ok(())
    }

    #[test]
    fn a_click_does_not_wait_for_the_keys_to_rest() -> TestResult {
        // The keyboard stays on the slider, as when a screen reader presses.
        let mut harness = after_held_arrow(3)?;
        harness
            .get_by_label("Lab duplicate sound")
            .click_accesskit();
        harness.step();
        assert_eq!(harness.state().changes, 1);
        assert_eq!(harness.state().asked, [SoundEdit::Duplicate]);
        assert_ne!(design(&harness), shaker()?.sounds.get(0).design);
        Ok(())
    }

    #[test]
    fn a_number_that_is_typed_stays_with_its_sound_when_another_is_chosen() -> TestResult {
        let mut harness = bench(two_sounds()?);
        // By its name alone, a slider is found at its number.
        click(&mut harness, "Lab stick");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("40".to_owned()));
        harness.run();
        click(&mut harness, "Lab sound Dry 2");
        assert_ne!(design(&harness), shaker()?.sounds.get(0).design);
        let second = harness.state().made.sounds.get(1).design;
        assert_eq!(second, Kit::shipped().start(Instrument::Tom));
        Ok(())
    }

    #[test]
    fn removing_the_sound_being_typed_in_does_not_change_its_neighbour() -> TestResult {
        let mut made = shaker()?;
        made.sounds.add_like(0);
        let neighbour = made.sounds.get(1).clone();
        let mut harness = bench(made);
        click(&mut harness, "Lab stick");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("40".to_owned()));
        harness.run();
        harness
            .get_by_label("Lab remove the sound")
            .click_accesskit();
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(harness.state().made.sounds.count(), 1);
        assert_eq!(harness.state().made.sounds.get(0), &neighbour);
        Ok(())
    }

    #[test]
    fn a_number_that_is_being_typed_never_reaches_another_sound() -> TestResult {
        let mut made = shaker()?;
        made.sounds.add_like(0);
        let mut harness = bench(made);
        click(&mut harness, "Lab stick");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("40".to_owned()));
        harness.run();
        // The keyboard stays in the field, as when a screen reader presses.
        harness.get_by_label("Lab sound Dry 2").click_accesskit();
        harness.run();
        assert_eq!(harness.state().chosen, Some(1));
        harness.key_press(egui::Key::Enter);
        harness.run();
        let second = harness.state().made.sounds.get(1).design;
        assert_eq!(second, shaker()?.sounds.get(0).design);
        Ok(())
    }

    #[test]
    fn a_name_of_another_sound_is_not_given_and_a_draft_stays_with_its_sound() -> TestResult {
        let mut harness = bench(two_sounds()?);
        click(&mut harness, "Lab sound Dry 2");
        let problem = "another sound of this instrument is called Dry";
        erase(&mut harness, "Lab sound name", 2);
        assert_eq!(names(&harness), ["Dry", "Dry 2"]);
        assert!(harness.query_by_label(problem).is_some());
        click(&mut harness, "Lab sound Dry");
        let value = |harness: &Harness<'_, Bench>| {
            let field = harness.get_by_label("Lab sound name");
            field.accesskit_node().value()
        };
        assert_eq!(value(&harness).as_deref(), Some("Dry"));
        assert!(harness.query_by_label(problem).is_none());
        click(&mut harness, "Lab sound Dry 2");
        erase(&mut harness, "Lab sound name", 5);
        harness.get_by_label("Lab sound name").type_text("Wet");
        harness.run();
        assert_eq!(names(&harness), ["Dry", "Wet"]);
        assert_eq!(harness.state().made.name.as_str(), "Shaker");
        Ok(())
    }

    #[test]
    fn a_sound_with_a_file_has_no_knobs_until_they_are_asked_for() -> TestResult {
        let mut made = shaker()?;
        made.sounds = MadeSound {
            file: Some("/sounds/clap.wav".into()),
            ..made.sounds.get(0).clone()
        }
        .into();
        let mut harness = bench(made);
        assert!(harness.query_by_label("Plays clap.wav").is_some());
        assert!(harness.query_by_label("Lab wash").is_none());
        assert!(harness.query_by_label("Lab load preset").is_none());
        click(&mut harness, "Lab use the knobs instead");
        assert!(harness.query_by_label("Lab load preset").is_some());
        assert_eq!(*harness.state().made, shaker()?);
        assert!(harness.query_by_label("Lab wash").is_some());
        Ok(())
    }

    #[test]
    fn a_track_with_a_file_of_its_own_has_no_sound_chosen() -> TestResult {
        let mut harness = bench(two_sounds()?);
        harness.state_mut().chosen = None;
        harness.run();
        let note = "This track plays a WAV file of its own. Choose a sound to hear the instrument.";
        assert!(harness.query_by_label(note).is_some());
        assert!(harness.query_by_label("Lab wash").is_none());
        assert!(harness.query_by_label("Lab sound name").is_none());
        click(&mut harness, "Lab sound Dry");
        assert_eq!(harness.state().asked, [SoundEdit::Choose(0)]);
        assert!(harness.query_by_label(note).is_none());
        Ok(())
    }

    #[test]
    fn a_change_that_is_held_does_not_land_on_another_sound() -> TestResult {
        let made = two_sounds()?;
        let mut draft = Draft::new(&made);
        draft.made.sounds.get_mut(0).design = Kit::shipped().start(Instrument::Kick);
        // The sound is removed on another track meanwhile.
        let mut now = made.clone();
        now.sounds.remove(0);
        assert_eq!(draft.clone().of_now(&now).made, now);
        // Without that, it goes on beside whatever else changed.
        let tint = Tint::Forest;
        let renewed = draft.clone().of_now(&MadeInstrument { tint, ..made });
        assert_eq!(renewed.made, MadeInstrument { tint, ..draft.made });
        Ok(())
    }

    #[test]
    fn a_share_is_typed_as_a_percentage() {
        assert_eq!(percent("75%"), Some(0.75));
        assert_eq!(percent(" 5 "), Some(0.05));
        assert_eq!(percent("loud"), None);
    }

    #[test]
    fn loading_a_previous_drum_reopens_the_preset_list_on_that_drum() -> TestResult {
        let mut harness = bench(shaker()?);
        for (family, preset) in [
            ("Kick presets", "Kick · Deep"),
            ("Tom presets", "Tom · Low · Centre"),
            ("Kick presets", "Kick · Deep"),
        ] {
            click(&mut harness, "Lab load preset");
            click(&mut harness, family);
            click(&mut harness, preset);
        }
        click(&mut harness, "Lab load preset");
        assert!(
            harness.query_by_label("Tom · Low · Centre").is_none(),
            "a stale Tom selection hid the chosen kick"
        );
        assert_eq!(
            harness
                .get_by_label("Kick · Deep")
                .accesskit_node()
                .toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        Ok(())
    }

    #[test]
    fn abandoning_a_browse_keeps_the_current_preset_in_view() -> TestResult {
        let mut harness = bench(shaker()?);
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Kick · Deep");
        click(&mut harness, "Lab load preset");
        click(&mut harness, "Tom presets");
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.query_by_label("Tom · Low · Centre").is_none());
        click(&mut harness, "Lab load preset");
        assert!(
            harness.query_by_label("Tom · Low · Centre").is_none(),
            "Escape kept the abandoned family"
        );
        harness.get_by_label("Kick · Deep");
        Ok(())
    }
}
