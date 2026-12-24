//! Tests of what happens to a change that is still being made, in a number field
//! or with the keys on a slider, when the user does the next thing.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use eframe::egui;
use egui_kittest::kittest::Queryable as _;
use egui_kittest::{Harness, Node};
use syzygy::model::Model;
use syzygy_audio::Design;

use super::closing::Then;
use super::test_support::{answer, with_model, with_sound};
use super::ui_tests::row;
use super::{DrumApp, Window};
use crate::fake::{self, Call, SharedHost};
use crate::fixtures::{four_tracks, row_mut, shaker};
use crate::menu::MenuAction;

type TestResult = Result<(), Box<dyn Error>>;
type Shown = Harness<'static, DrumApp>;

const TEMPO: &str = "Tempo in beats per minute";

/// A window that is drawn as often as a real one, so that what waits for the end
/// of a key press still waits in the next frame.
fn shown(app: DrumApp) -> Shown {
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, 1400.0))
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(200)
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app);
    syzygy::theme::install(&harness.ctx);
    steps(&mut harness, 5);
    harness
}

fn steps(harness: &mut Shown, count: usize) {
    for _ in 0..count {
        harness.step();
    }
}

/// An app with a menu, whose first track plays an instrument that somebody made.
/// It keeps its own files in the folder `data`.
fn with_maker(
    data: Option<&Path>,
) -> Result<(Shown, Sender<MenuAction>, SharedHost), Box<dyn Error>> {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let host = fake::host([]);
    host.borrow_mut().data_folder = data.map(Path::to_owned);
    let (menu, events) = mpsc::channel();
    let app = with_model(host.clone(), model).with_menu_events(events);
    let mut harness = shown(app);
    for label in ["Track 1 instrument", "Change Shaker…"] {
        harness.get_by_label(label).click();
        steps(&mut harness, 30);
    }
    Ok((harness, menu, host))
}

fn slider<'a>(harness: &'a Shown, label: &'a str) -> Node<'a> {
    harness.get_by(move |node| {
        node.role() == egui::Role::Slider && node.label().as_deref() == Some(label)
    })
}

/// Moves the stick knob of the first track by a key, and stops before the moment
/// in which the change would count by itself.
fn nudge(harness: &mut Shown) -> Result<Design, Box<dyn Error>> {
    slider(harness, "Track 1 stick").focus();
    steps(harness, 30);
    let before = design(&harness.state().model)?;
    harness.key_press(egui::Key::ArrowRight);
    harness.step();
    assert_eq!(design(&harness.state().model)?, before);
    Ok(before)
}

fn design(model: &Model) -> Result<Design, Box<dyn Error>> {
    let row = model.rows.first().ok_or("no track")?;
    Ok(row
        .instrument
        .made()
        .ok_or("not made")?
        .sounds
        .get(0)
        .design)
}

fn type_text(harness: &mut Shown, text: &str) {
    for letter in text.chars() {
        harness.event(egui::Event::Text(letter.into()));
        harness.step();
    }
}

fn pointer(harness: &mut Shown, pos: egui::Pos2, pressed: bool) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.event(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    steps(harness, 3);
}

#[test]
fn a_typed_tempo_counts_once_it_is_complete() {
    let (app, output, _host) = with_sound();
    let mut harness = shown(app);
    output.borrow_mut().calls.clear();
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    let before = harness.state().model.bpm;
    type_text(&mut harness, "140");
    assert_eq!(harness.state().model.bpm, before);
    harness.key_press(egui::Key::Enter);
    steps(&mut harness, 5);
    let sent: Vec<u16> = output
        .borrow()
        .calls
        .iter()
        .filter_map(|call| match call {
            Call::Tempo(tempo) => Some(*tempo),
            _ => None,
        })
        .collect();
    // Neither 20, which 1 would have been, nor 14 on the way.
    assert_eq!(sent, [140]);
}

#[test]
fn a_number_that_is_being_typed_is_saved_and_can_be_typed_on() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("groove.json");
    let (mut harness, menu, host) = with_maker(None)?;
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    type_text(&mut harness, "93");
    let field = harness.ctx.memory(egui::Memory::focused);
    answer(&host, path.clone());
    menu.send(MenuAction::SaveAs)?;
    harness.step();
    assert_eq!(crate::storage::load(&path)?.bpm.bpm(), 93);
    assert!(!harness.state().is_edited());
    steps(&mut harness, 2);
    assert!(field.is_some());
    assert_eq!(harness.ctx.memory(egui::Memory::focused), field);
    Ok(())
}

#[test]
fn a_knob_moved_by_a_key_counts_for_save_and_quit() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("groove.json");
    let (mut harness, menu, _host) = with_maker(None)?;
    assert!(harness.state_mut().save_to(&path));
    let before = nudge(&mut harness)?;
    menu.send(MenuAction::Save)?;
    harness.step();
    assert_ne!(design(&crate::storage::load(&path)?)?, before);
    assert!(!harness.state().is_edited());

    nudge(&mut harness)?;
    menu.send(MenuAction::Quit)?;
    harness.step();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!(!matches!(harness.state().window, Window::Closing));
    Ok(())
}

#[test]
fn a_knob_moved_by_a_key_and_the_click_that_follows_both_count() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    let before = nudge(&mut harness)?;
    harness.get_by_label("Track 3 step 1: rest").click();
    steps(&mut harness, 60);
    assert_ne!(design(&harness.state().model)?, before);
    harness.get_by_label("Track 3 step 1: stroke");

    // On the same track.
    let before = nudge(&mut harness)?;
    let length = row(&harness, 0)?.cell.len().get();
    harness.get_by_label("Track 1 longer cell").click();
    steps(&mut harness, 60);
    assert_ne!(design(&harness.state().model)?, before);
    assert_eq!(row(&harness, 0)?.cell.len().get(), length + 1);

    // Also when the click adds a sound to that very instrument.
    let before = nudge(&mut harness)?;
    harness.get_by_label("Track 1 add a sound").click();
    steps(&mut harness, 60);
    assert_ne!(design(&harness.state().model)?, before);
    assert_eq!(row(&harness, 0)?.instrument.sound_names(), ["Dry", "Dry 2"]);
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 2");
    harness.get_by_label("Track 1 sound Dry").click();
    steps(&mut harness, 60);

    // And when the track with the knob gets another number.
    let before = nudge(&mut harness)?;
    harness.get_by_label("Remove track 2").click();
    steps(&mut harness, 60);
    assert_ne!(design(&harness.state().model)?, before);
    assert_eq!(harness.state().model.rows.len(), 3);
    Ok(())
}

#[test]
fn a_knob_stays_with_its_track_when_the_click_removes_one_above() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    harness.state_mut().model.rows.swap(0, 2);
    steps(&mut harness, 5);
    let last = |harness: &Shown| -> Result<Design, Box<dyn Error>> {
        let made = harness.state().model.made_instruments();
        Ok(made.first().ok_or("not made")?.sounds.get(0).design)
    };
    let before = last(&harness)?;
    slider(&harness, "Track 3 stick").focus();
    steps(&mut harness, 30);
    harness.key_press(egui::Key::ArrowRight);
    harness.step();
    harness.get_by_label("Remove track 1").click();
    steps(&mut harness, 60);
    assert_eq!(harness.state().model.rows.len(), 3);
    assert_ne!(last(&harness)?, before);
    Ok(())
}

#[test]
fn an_instrument_is_kept_as_it_was_just_changed() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _menu, _host) = with_maker(Some(folder.path()))?;
    let before = nudge(&mut harness)?;
    harness
        .get_by_label("Track 1 add to my instruments")
        .click();
    steps(&mut harness, 60);
    let app = harness.state();
    let kept: Vec<Design> = app
        .shelf
        .own()
        .iter()
        .map(|made| made.sounds.get(0).design)
        .collect();
    assert_ne!(kept, [before]);
    assert_eq!(kept, [design(&app.model)?]);
    Ok(())
}

#[test]
fn a_text_field_lets_go_of_the_keyboard_when_a_slider_is_dragged() -> TestResult {
    let (app, output, _host) = with_sound();
    let mut harness = shown(app);
    let field = harness.get_by_label("Track 1 notation").rect();
    harness.get_by_label("Track 1 notation").click();
    steps(&mut harness, 5);
    // Not for a press inside it.
    pointer(&mut harness, field.center(), true);
    assert!(harness.ctx.text_edit_focused());
    pointer(&mut harness, field.center(), false);
    assert!(harness.ctx.text_edit_focused());

    let track = slider(&harness, "Track 1 volume").rect();
    pointer(&mut harness, track.center(), true);
    assert!(!harness.ctx.text_edit_focused());
    pointer(&mut harness, track.center() - egui::vec2(10.0, 0.0), false);
    let notation = row(&harness, 0)?.notation.clone();
    output.borrow_mut().calls.clear();
    harness.key_press(egui::Key::Space);
    harness.event(egui::Event::Text(" ".into()));
    steps(&mut harness, 5);
    assert_eq!(row(&harness, 0)?.notation, notation);
    assert!(output.borrow().calls.contains(&Call::Play));
    Ok(())
}

#[test]
fn escape_cancels_the_question_about_unsaved_changes() -> TestResult {
    let (mut harness, menu, _host) = with_maker(None)?;
    harness.state_mut().model.cycle_step(0, 0);
    menu.send(MenuAction::Quit)?;
    steps(&mut harness, 3);
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.key_press(egui::Key::Escape);
    steps(&mut harness, 3);
    assert_eq!(harness.state().pending_action(), None);
    assert!(matches!(harness.state().window, Window::Open));
    assert!(harness.state().is_edited());

    // The offer of a recovered pattern cannot be asked again, so no key answers it.
    harness.state_mut().recovered = Some(four_tracks());
    steps(&mut harness, 3);
    harness.key_press(egui::Key::Escape);
    steps(&mut harness, 3);
    assert!(harness.state().recovered.is_some());
    Ok(())
}
