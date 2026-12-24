//! The panel that an instrument is made in: its name, its colour, its MIDI note
//! and the knobs of its sound.
//!
//! The window shows it under a track and the sound lab shows it as its main
//! part, so what one can do the other can too. It does not know which kinds of
//! instrument there are: it draws the knobs that a [`Design`] says it has.

use std::time::Duration;

use eframe::egui::{
    self, Align, ComboBox, Id, Layout, Role, Sense, Slider, Stroke, TextEdit, WidgetInfo,
    emath::round_to_decimals,
};
use syzygy_audio::{Design, Knob, Unit};
use syzygy_engine::PercussionKey;

use crate::instrument::{InstrumentName, MadeInstrument, Tint};
use crate::theme;
use crate::widgets::{paint_dot, paint_focus, style_sliders};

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
    /// The text of the name field, which may not be a name yet.
    text: String,
    /// The name it had before anything was typed, which it has again while the
    /// text cannot be its name.
    name_before: InstrumentName,
    /// The last change of a knob by a key, until it counts.
    keyed: Option<Keyed>,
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
    fn new(made: &MadeInstrument) -> Self {
        Self {
            of: made.clone(),
            made: made.clone(),
            text: made.name.to_string(),
            name_before: made.name.clone(),
            keyed: None,
        }
    }

    /// The text as the name of this instrument, or why it cannot be.
    fn typed_name(&self, taken: &dyn Fn(&str) -> bool) -> Result<InstrumentName, String> {
        let name = InstrumentName::new(&self.text).map_err(|problem| problem.to_string())?;
        // Its own name is not taken, even if another one has it from before.
        if name != self.made.name && name != self.name_before && taken(name.as_str()) {
            return Err(format!(
                "another instrument of this pattern is called {name}"
            ));
        }
        Ok(name)
    }
}

/// Draws the controls for `made`. Returns the instrument as it is now, if it
/// was changed.
///
/// `scope` says whose controls they are ("Track 3") and names them for screen
/// readers. `taken` says which names belong to another instrument beside this one.
/// It cannot get one of those, not even in the middle of typing: two that are
/// equal in everything are one instrument, and would stay so.
pub fn instrument_maker(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    made: &MadeInstrument,
    taken: &dyn Fn(&str) -> bool,
) -> Option<MadeInstrument> {
    let mut draft = ui
        .data(|data| data.get_temp::<Draft>(id))
        .filter(|draft| draft.of == *made)
        .unwrap_or_else(|| Draft::new(made));
    ui.horizontal_wrapped(|ui| {
        name_field(ui, id, scope, &mut draft, taken);
        tint_picker(ui, scope, &mut draft.made.tint);
        key_picker(ui, id, scope, &mut draft.made.key);
        start_picker(ui, id, scope, &mut draft.made.design);
    });
    if let Err(problem) = draft.typed_name(taken) {
        ui.colored_label(ui.visuals().error_fg_color, problem);
    }
    let design = draft.made.design;
    let dragged = ui
        .horizontal_wrapped(|ui| {
            let theme = theme::theme_of(ui);
            let accent = theme::instrument_accent(draft.made.tint, theme);
            style_sliders(ui, theme, Some(accent));
            let mut dragged = false;
            for knob in draft.made.design.knobs() {
                dragged |= knob_slider(ui, scope, knob);
            }
            dragged
        })
        .inner;
    let turned = draft.made.design != design;
    let held = dragged || keys_are_busy(ui, turned, &mut draft.keyed);
    let changed = (!held && draft.made != *made).then(|| draft.made.clone());
    if let Some(changed) = &changed {
        draft.of = changed.clone();
    }
    ui.data_mut(|data| data.insert_temp(id, draft));
    changed
}

/// Whether more key presses on a knob may follow, so that its sound is not made
/// yet. `turned` says whether a knob was turned in this frame, by whatever means.
fn keys_are_busy(ui: &egui::Ui, turned: bool, keyed: &mut Option<Keyed>) -> bool {
    let focus = ui.memory(egui::Memory::focused);
    let (at, by_pointer) = ui.input(|input| {
        let pointer = &input.pointer;
        (input.time, pointer.any_down() || pointer.any_released())
    });
    if turned && !by_pointer {
        *keyed = Some(Keyed { at, focus });
    }
    let wait = keyed.and_then(|keyed| keyed.wait(at, focus));
    match wait {
        Some(left) => ui
            .ctx()
            .request_repaint_after(Duration::from_secs_f64(left)),
        None => *keyed = None,
    }
    wait.is_some()
}

/// The name. Text that cannot be one is kept while it is being typed. The
/// instrument has its old name meanwhile, which the field shows once it is left.
fn name_field(
    ui: &mut egui::Ui,
    id: Id,
    scope: &str,
    draft: &mut Draft,
    taken: &dyn Fn(&str) -> bool,
) {
    let label = ui.label("Name");
    let field = ui
        .add(
            TextEdit::singleline(&mut draft.text)
                .id(id.with("name"))
                .char_limit(InstrumentName::MAX_LEN)
                .desired_width(112.0),
        )
        .labelled_by(label.id);
    if field.gained_focus() {
        draft.name_before = draft.made.name.clone();
    }
    if field.changed() {
        let name = draft.typed_name(taken);
        draft.made.name = name.unwrap_or_else(|_| draft.name_before.clone());
    }
    if field.lost_focus() {
        draft.text = draft.made.name.to_string();
    }
    field.accessible_name(format!("{scope} instrument name"));
}

/// The colours, side by side, with a ring around the one it has.
fn tint_picker(ui: &mut egui::Ui, scope: &str, tint: &mut Tint) {
    let theme = theme::theme_of(ui);
    ui.label("Colour");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for one in Tint::ALL {
            let size = egui::vec2(SWATCH, theme::CONTROL_HEIGHT);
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
            paint_focus(ui, &response, rect);
            if response.on_hover_text(one.name()).clicked() {
                *tint = one;
            }
        }
    });
}

/// The key that MIDI files play it on, with the sound that General MIDI has there.
fn key_picker(ui: &mut egui::Ui, id: Id, scope: &str, key: &mut PercussionKey) {
    let text = |key: PercussionKey| format!("{} {}", key.number(), key.name());
    ui.label("MIDI note");
    ComboBox::from_id_salt(id.with("key"))
        .selected_text(text(*key))
        .width(160.0)
        .show_ui(ui, |ui| {
            for one in PercussionKey::all() {
                ui.selectable_value(key, one, text(one));
            }
        })
        .response
        .on_hover_text("What other music programs play when you export a MIDI file")
        .accessible_name(format!("{scope} MIDI note"));
}

/// The known instruments to start again from. The knobs go to where they stand
/// for that one; the name, the colour and the note stay.
fn start_picker(ui: &mut egui::Ui, id: Id, scope: &str, design: &mut Design) {
    ui.label("Start from");
    ComboBox::from_id_salt(id.with("start"))
        .selected_text("Choose…")
        .width(98.0)
        .show_ui(ui, |ui| {
            for (name, start) in Design::STARTS {
                if ui.selectable_label(*design == start, name).clicked() {
                    *design = start;
                }
            }
        })
        .response
        .accessible_name(format!("{scope} start from"));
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
        let response = ui
            .add(slider)
            .on_hover_text(knob.help)
            .accessible_name(name);
        if (turned - shown).abs() > f64::EPSILON {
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
    use crate::fixtures::shaker;
    use crate::instrument::NameError;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use egui_kittest::{Harness, HarnessBuilder};
    use syzygy_audio::Drum;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A window with only the panel in it, which does what the panel says.
    struct Bench {
        made: MadeInstrument,
        /// How many times the instrument changed.
        changes: usize,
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
                let taken = |name: &str| name == "Maraca";
                if let Some(made) = instrument_maker(ui, id, "Lab", &bench.made, &taken) {
                    bench.made = made;
                    bench.changes += 1;
                }
            },
            Bench { made, changes: 0 },
        )
    }

    #[test]
    fn showing_an_instrument_does_not_change_it() -> TestResult {
        let mut made = shaker()?;
        for (_, start) in Design::STARTS {
            made.design = start;
            // Finer than a slider shows.
            for knob in made.design.knobs() {
                *knob.value = knob.range.start() + (knob.range.end() - knob.range.start()) / 3.0;
            }
            let mut harness = bench(made.clone());
            harness.run();
            assert_eq!(harness.state().changes, 0);
            assert_eq!(harness.state().made, made);
        }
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
        assert_ne!(harness.state().made.design, shaker()?.design);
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
        assert_ne!(harness.state().made.design, shaker()?.design);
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
        harness.state_mut().made = shaker()?;
        harness.run();
        assert_eq!(harness.state().made, shaker()?);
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
        assert!(
            harness
                .query_by_label("an instrument needs a name")
                .is_some()
        );
        harness
            .get_by_label("Lab instrument name")
            .type_text("Egg ");
        harness.run();
        assert_eq!(harness.state().made.name.as_str(), "Egg");
        assert!(
            harness
                .query_by_label("an instrument needs a name")
                .is_none()
        );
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
    fn erase(harness: &mut Harness<'static, Bench>, letters: usize) {
        harness.get_by_label("Lab instrument name").focus();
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
        erase(&mut harness, "Shaker".len());
        // Already now, in case the pattern is saved at this moment.
        assert_eq!(harness.state().made.name.as_str(), "Shaker");
        harness.key_press(egui::Key::Enter);
        harness.run();
        let field = harness.get_by_label("Lab instrument name");
        assert_eq!(field.accesskit_node().value().as_deref(), Some("Shaker"));
        assert_eq!(harness.state().made, shaker()?);
        Ok(())
    }

    #[test]
    fn a_name_that_another_instrument_has_is_not_given() -> TestResult {
        let mut made = shaker()?;
        made.name = InstrumentName::new("Maraca 2")?;
        let mut harness = bench(made);
        let problem = "another instrument of this pattern is called Maraca";
        erase(&mut harness, 1);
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
        made.name = InstrumentName::new("Maraca")?;
        let mut harness = bench(made);
        harness.run();
        let problem = "another instrument of this pattern is called Maraca";
        assert!(harness.query_by_label(problem).is_none());
        Ok(())
    }

    #[test]
    fn the_note_and_the_start_come_from_lists() -> TestResult {
        let mut harness = bench(shaker()?);
        harness.get_by_label("Lab MIDI note").click();
        harness.run();
        harness.get_by_label("36 Bass Drum 1").click();
        harness.run();
        assert_eq!(harness.state().made.key.number(), 36);
        harness.get_by_label("Lab start from").click();
        harness.run();
        harness.get_by_label("Tom").click();
        harness.run();
        let made = &harness.state().made;
        assert_eq!(made.design, Design::Drum(Drum::TOM));
        assert_eq!((made.name.as_str(), made.key.number()), ("Shaker", 36));
        // Its knobs are those of a drum now.
        assert!(harness.query_by_label("Lab snare wires").is_some());
        assert!(harness.query_by_label("Lab wash").is_none());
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

    #[test]
    fn a_share_is_typed_as_a_percentage() {
        assert_eq!(percent("75%"), Some(0.75));
        assert_eq!(percent(" 5 "), Some(0.05));
        assert_eq!(percent("loud"), None);
    }
}
