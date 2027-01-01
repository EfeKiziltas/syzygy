//! Tests of what happens to a change that is still being made, in a number field
//! or with the keys on a slider, when the user does the next thing.

use std::error::Error;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use eframe::egui;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use egui_kittest::{Harness, Node};
use syzygy::maker_footer::Choice;
use syzygy_audio::{Design, Transport};
use syzygy_document::instrument::Tint;
use syzygy_document::model::{Model, SoundChoice, StepChoice};

use super::closing::Then;
use super::closing_tests::press_close;
use super::test_support::{
    answer, calls, delayed_click, mouse_button, quiet_for, window_commands, with_menu, with_model,
    with_sound, with_sound_for,
};
use super::ui_tests::row;
use super::{DrumApp, Phase};
use crate::audio_link::RECONNECT_INTERVAL;
use crate::fake::{self, Call, SharedHost};
use crate::menu::MenuAction;
use crate::ui::Request;
use syzygy_document::fixtures::{four_tracks, row_mut, shaker};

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
        .build_eframe(|_| app);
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
    harness.get_by_label("Track 1 edit the instrument").click();
    steps(&mut harness, 30);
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

/// A press and release delivered together, without a UI pass between them.
fn quick_click(h: &mut Shown, at: egui::Pos2) {
    h.input_mut().events.extend([
        egui::Event::PointerMoved(at),
        mouse_button(at, true),
        mouse_button(at, false),
    ]);
}

fn pointer(harness: &mut Shown, pos: egui::Pos2, pressed: bool) {
    harness.event(egui::Event::PointerMoved(pos));
    harness.event(mouse_button(pos, pressed));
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
    assert_eq!(syzygy_document::storage::load(&path)?.bpm.bpm(), 93);
    assert!(!harness.state().is_edited());
    steps(&mut harness, 2);
    assert!(field.is_some());
    assert_eq!(harness.ctx.memory(egui::Memory::focused), field);
    Ok(())
}

#[test]
fn a_nudge_held_across_an_output_change_commits_silently_until_a_fresh_key() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let (app, output, host) = with_sound_for(model);
    let mut harness = shown(app);
    harness.get_by_label("Track 1 edit the instrument").click();
    steps(&mut harness, 30);
    let before = nudge(&mut harness)?;
    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    output.borrow_mut().failed = true;
    steps(&mut harness, 30);
    assert_ne!(design(&harness.state().model)?, before);
    let sent = calls(&next);
    assert!(sent.iter().any(|call| call.arrangement().is_some()));
    assert!(!sent.iter().any(|call| matches!(call, Call::Strike(..))));
    harness.key_press(egui::Key::ArrowRight);
    steps(&mut harness, 30);
    assert_eq!(
        calls(&next)
            .iter()
            .filter(|call| matches!(call, Call::Strike(..)))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn keyboard_undo_takes_back_an_unsettled_knob_before_the_previous_edit() -> TestResult {
    let press = |key, modifiers| egui::Event::Key {
        key,
        modifiers,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
    };
    for frames_between in [0, 1] {
        let (mut harness, _menu, _host) = with_maker(None)?;
        harness.get_by_label("Track 3 step 1: rest").click();
        steps(&mut harness, 5);
        slider(&harness, "Track 1 stick").focus();
        steps(&mut harness, 30);
        let before = design(&harness.state().model)?;
        harness
            .input_mut()
            .events
            .push(press(egui::Key::ArrowRight, egui::Modifiers::NONE));
        steps(&mut harness, frames_between);
        assert_eq!(design(&harness.state().model)?, before);
        harness
            .input_mut()
            .events
            .push(press(egui::Key::Z, egui::Modifiers::COMMAND));
        steps(&mut harness, 30);
        assert_eq!(design(&harness.state().model)?, before);
        harness.get_by_label("Track 3 step 1: stroke");
        harness.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Z,
        );
        steps(&mut harness, 30);
        assert_ne!(design(&harness.state().model)?, before);
        harness.get_by_label("Track 3 step 1: stroke");
    }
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
    assert_ne!(design(&syzygy_document::storage::load(&path)?)?, before);
    assert!(!harness.state().is_edited());

    nudge(&mut harness)?;
    menu.send(MenuAction::Quit)?;
    harness.step();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!(!matches!(harness.state().window.phase, Phase::Closing));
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
    harness.get_by_label("Track 1 duplicate sound").click();
    steps(&mut harness, 60);
    assert_ne!(design(&harness.state().model)?, before);
    assert_eq!(
        row(&harness, 0)?.instrument.sounds().names(),
        ["Dry", "Dry 2"]
    );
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
        .get_by_label("Track 1 save to my instruments")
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
    assert!(matches!(harness.state().window.phase, Phase::Editing));
    assert!(harness.state().is_edited());

    // The offer of a recovered pattern cannot be asked again, so no key answers it.
    harness.state_mut().recovered = Some(four_tracks());
    steps(&mut harness, 3);
    harness.key_press(egui::Key::Escape);
    steps(&mut harness, 3);
    assert!(harness.state().recovered.is_some());
    Ok(())
}

/// Types `text` into the number of the stick knob of the first track.
fn type_stick(harness: &mut Shown, text: &str) {
    let number = harness.get_by(|node| {
        node.role() != egui::Role::Slider && node.label().as_deref() == Some("Track 1 stick")
    });
    number.click();
    steps(harness, 5);
    type_text(harness, text);
}

fn stick(model: &Model) -> Result<f64, Box<dyn Error>> {
    let mut design = design(model)?;
    let knobs = design.knobs();
    let stick = knobs.iter().find(|knob| knob.id == "stick");
    Ok(*stick.ok_or("no stick")?.value)
}

#[test]
fn a_number_typed_into_a_knob_counts_for_save_and_quit() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("groove.json");
    let (mut harness, menu, _host) = with_maker(None)?;
    assert!(harness.state_mut().save_to(&path));
    // The notice about it moves the knobs down.
    steps(&mut harness, 5);
    type_stick(&mut harness, "40");
    menu.send(MenuAction::Save)?;
    harness.step();
    assert!((stick(&syzygy_document::storage::load(&path)?)? - 0.4).abs() < 1e-9);
    assert!(!harness.state().is_edited());

    // With Enter it counts at once, and need not wait like a key that is held.
    type_stick(&mut harness, "50");
    harness.key_press(egui::Key::Enter);
    steps(&mut harness, 2);
    assert!((stick(&harness.state().model)? - 0.5).abs() < 1e-9);

    type_stick(&mut harness, "60");
    menu.send(MenuAction::Quit)?;
    harness.step();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!((stick(&harness.state().model)? - 0.6).abs() < 1e-9);
    Ok(())
}

#[test]
fn a_knob_that_the_mouse_holds_counts_for_quit() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, menu, _host) = with_maker(None)?;
    assert!(
        harness
            .state_mut()
            .save_to(&folder.path().join("groove.json"))
    );
    steps(&mut harness, 5);
    let place = slider(&harness, "Track 1 stick").rect().center();
    let before = stick(&harness.state().model)?;
    pointer(&mut harness, place, true);
    harness.event(egui::Event::PointerMoved(place + egui::vec2(20.0, 0.0)));
    steps(&mut harness, 3);
    // Not yet: its sound is made when it is let go of.
    assert!((stick(&harness.state().model)? - before).abs() < 1e-9);
    menu.send(MenuAction::Quit)?;
    harness.step();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!((stick(&harness.state().model)? - before).abs() > 0.1);
    Ok(())
}

#[test]
fn a_dragged_knob_counts_as_soon_as_it_is_let_go_of() -> TestResult {
    // Wherever the keyboard is meanwhile.
    for focused in [None, Some("Track 1 wash"), Some("Track 4 volume")] {
        let (mut harness, _menu, _host) = with_maker(None)?;
        if let Some(focused) = focused {
            slider(&harness, focused).focus();
            steps(&mut harness, 60);
        }
        let place = slider(&harness, "Track 1 stick").rect().center();
        let before = stick(&harness.state().model)?;
        pointer(&mut harness, place, true);
        pointer(&mut harness, place + egui::vec2(20.0, 0.0), false);
        let moved = stick(&harness.state().model)? - before;
        assert!(moved.abs() > 0.1, "{focused:?}");
    }
    Ok(())
}

#[test]
fn a_typed_knob_counts_as_soon_as_it_is_left() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    type_stick(&mut harness, "35");
    harness.key_press(egui::Key::Tab);
    steps(&mut harness, 2);
    assert!((stick(&harness.state().model)? - 0.35).abs() < 1e-9);
    Ok(())
}

#[test]
fn save_and_the_last_digit_can_arrive_in_the_same_frame() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("typed.json");
    for by_reader in [false, true] {
        let (mut harness, _menu, _host) = with_maker(None)?;
        assert!(harness.state_mut().save_to(&file));
        steps(&mut harness, 5);
        harness.get_by_label(TEMPO).click();
        steps(&mut harness, 5);
        type_text(&mut harness, "10");
        harness
            .input_mut()
            .events
            .push(egui::Event::Text("3".into()));
        let save = harness.get_by_label("Save");
        if by_reader {
            save.click_accesskit();
        } else {
            let at = save.rect().center();
            harness
                .input_mut()
                .events
                .push(egui::Event::PointerMoved(at));
            harness.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
            pointer(&mut harness, at, false);
        }
        steps(&mut harness, 8);
        assert_eq!(
            syzygy_document::storage::load(&file)?.bpm.bpm(),
            103,
            "reader {by_reader}"
        );
        assert!(!harness.state().is_edited());
    }
    Ok(())
}

#[test]
fn a_menu_choice_behind_discard_cannot_wait_for_escape() -> TestResult {
    let (mut harness, menu, output, host) = with_menu();
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Unsaved changes");
    menu.send(MenuAction::SaveAs)?;
    harness
        .input_mut()
        .events
        .push(super::test_support::space_bar());
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(harness.state().pending_action(), None);
    assert_eq!(host.borrow().asked, []);
    assert!(!calls(&output).contains(&Call::Play));
    Ok(())
}

#[test]
fn a_typed_number_counts_for_the_save_that_a_screen_reader_presses() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("groove.json");
    let (mut harness, _menu, _host) = with_maker(None)?;
    assert!(harness.state_mut().save_to(&file));
    steps(&mut harness, 5);
    harness.get_by_label("Tempo in beats per minute").click();
    steps(&mut harness, 5);
    type_text(&mut harness, "93");
    harness.get_by_label("Save").click_accesskit();
    steps(&mut harness, 5);
    assert_eq!(syzygy_document::storage::load(&file)?.bpm.bpm(), 93);
    assert!(!harness.state().is_edited());
    Ok(())
}

#[test]
fn save_leaves_the_tracks_where_they_are() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (menu, events) = mpsc::channel();
    let app = with_model(fake::host([]), four_tracks()).with_menu_events(events);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1100.0, crate::MIN_SIZE.y))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app);
    syzygy::theme::install(&harness.ctx);
    assert!(harness.state_mut().save_to(&folder.path().join("a.json")));
    steps(&mut harness, 5);
    harness.get_by_label("Track 1 notation").click();
    steps(&mut harness, 10);
    // A track that is still in sight afterwards.
    let top = |harness: &Shown| harness.get_by_label("Track 3 notation").rect().top();
    harness.hover_at(egui::pos2(500.0, 350.0));
    for _ in 0..3 {
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -40.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Wheel,
        });
        harness.step();
    }
    steps(&mut harness, 60);
    let scrolled = top(&harness);
    // The field with the keyboard is out of sight.
    let field = harness.get_by_label("Track 1 notation").rect();
    assert!(field.bottom() <= 0.0, "{field}");
    assert!(
        harness
            .ctx
            .content_rect()
            .contains(egui::pos2(0.0, scrolled)),
        "scrolled to {scrolled}, track 1 at {field}"
    );
    menu.send(MenuAction::Save)?;
    steps(&mut harness, 60);
    assert!((top(&harness) - scrolled).abs() < 1.0);
    // The keyboard is in the field again.
    assert!(harness.ctx.text_edit_focused());
    Ok(())
}

#[test]
fn the_window_is_drawn_again_when_the_keys_have_rested() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    nudge(&mut harness)?;
    // Until nothing that moves on screen asks for another frame.
    steps(&mut harness, 12);
    let output = &harness.output().viewport_output;
    let root = output.get(&egui::ViewportId::ROOT).ok_or("no window")?;
    assert!(root.repaint_delay <= std::time::Duration::from_millis(300));
    Ok(())
}

#[test]
fn what_a_screen_reader_presses_does_not_wait_for_the_keys() -> TestResult {
    let folder = tempfile::tempdir()?;
    for button in [
        "Track 1 done with the instrument",
        "Track 1 edit the instrument",
        "Track 1 save to my instruments",
        "Track 1 duplicate sound",
        "Track 1 colour forest",
        "Remove track 2",
    ] {
        let (mut harness, _menu, _host) = with_maker(Some(folder.path()))?;
        let before = nudge(&mut harness)?;
        harness.get_by_label(button).click_accesskit();
        harness.step();
        let now = design(&harness.state().model)?;
        assert_ne!(now, before, "{button}");
        if button.ends_with("my instruments") {
            let kept = harness.state().shelf.own().first().ok_or("not kept")?;
            assert_eq!(kept.sounds.get(0).design, now);
        }
    }
    let (mut harness, _menu, _host) = with_maker(None)?;
    harness.state_mut().model.cycle_step(1, 1);
    let edited = row(&harness, 1)?.cell.clone();
    let before = nudge(&mut harness)?;
    harness.get_by_label("Undo").click_accesskit();
    steps(&mut harness, 60);
    // It takes back the knob, and not the step before it.
    assert_eq!(design(&harness.state().model)?, before);
    assert_eq!(row(&harness, 1)?.cell, edited);
    harness.get_by_label("Redo").click_accesskit();
    steps(&mut harness, 5);
    assert_ne!(design(&harness.state().model)?, before);
    Ok(())
}

/// Tracks 1 and 3 play one instrument with the sounds "Dry", "Dry 2" and "Dry 3",
/// of which track 3 plays the last one. The instrument is open on both.
fn two_open(data: &Path) -> Result<Shown, Box<dyn Error>> {
    let mut made = shaker()?;
    for _ in 0..3 {
        made.sounds.add_like(0);
    }
    let shared = Arc::new(made);
    let mut model = four_tracks();
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&shared));
    }
    model.set_sound(2, SoundChoice::builtin(2));
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.to_owned());
    let mut harness = shown(with_model(host, model));
    for index in [0, 2] {
        let id = row(&harness, index)?.id;
        crate::ui::Section::Instrument.set_open(&harness.ctx, id, true);
    }
    steps(&mut harness, 60);
    Ok(harness)
}

/// Where the stick of the sound called `name` stands.
fn stick_of(harness: &Shown, name: &str) -> Result<f64, Box<dyn Error>> {
    let made = harness.state().model.made_instruments();
    let mut sounds = made.first().ok_or("not made")?.sounds.iter();
    let sound = sounds.find(|sound| sound.name.as_str() == name);
    let mut design = sound.ok_or("no such sound")?.design;
    let knobs = design.knobs();
    let stick = knobs.iter().find(|knob| knob.id == "stick");
    Ok(*stick.ok_or("no stick")?.value)
}

#[test]
fn saving_a_shared_instrument_waits_until_its_other_track_lets_go() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = two_open(folder.path())?;
    let before = design(&harness.state().model)?;
    let place = slider(&harness, "Track 1 stick").rect().center();
    let end = place + egui::vec2(20.0, 0.0);
    pointer(&mut harness, place, true);
    harness.event(egui::Event::PointerMoved(end));
    steps(&mut harness, 3);
    let button = "Track 3 save to my instruments";
    let press = delayed_click(harness.get_by_label(button));
    harness.get_by_label(button).click_accesskit();
    harness.step();
    assert_eq!(harness.state().shelf.own().len(), 0);
    pointer(&mut harness, end, false);
    steps(&mut harness, 3);
    let after = design(&harness.state().model)?;
    assert_ne!(before, after);
    harness.event(press);
    harness.run();
    assert_eq!(harness.state().shelf.own().len(), 0);
    harness.get_by_label(button).click_accesskit();
    harness.step();
    let kept = harness.state().shelf.own().first().ok_or("lost the save")?;
    assert_eq!(kept.sounds.get(0).design, after);
    Ok(())
}

#[test]
fn saving_from_either_track_keeps_the_last_knob_edit_on_the_other() -> TestResult {
    for (number, place, other) in [(1, 0, 3), (3, 2, 1)] {
        let folder = tempfile::tempdir()?;
        let mut harness = two_open(folder.path())?;
        let before = row(&harness, 0)?.instrument.sounds().get(place).design;
        slider(&harness, &format!("Track {number} stick")).focus();
        steps(&mut harness, 30);
        harness.key_press(egui::Key::ArrowRight);
        harness.step();
        harness
            .get_by_label(&format!("Track {other} save to my instruments"))
            .click_accesskit();
        harness.step();
        let now = row(&harness, 0)?.instrument.sounds().get(place).design;
        assert_ne!(before, now);
        let kept = harness.state().shelf.own().first().ok_or("lost the save")?;
        assert_eq!(kept.sounds.get(place).design, now);
    }
    Ok(())
}

#[test]
fn a_knob_on_one_track_and_a_click_on_another_of_the_same_instrument_both_count() -> TestResult {
    let folder = tempfile::tempdir()?;
    for (knob, turned, other) in [("Track 3 stick", "Dry 3", 1), ("Track 1 stick", "Dry", 3)] {
        for by_mouse in [true, false] {
            for button in ["duplicate sound", "remove the sound", "colour forest"] {
                let mut harness = two_open(folder.path())?;
                let before = stick_of(&harness, turned)?;
                slider(&harness, knob).focus();
                steps(&mut harness, 30);
                harness.key_press(egui::Key::ArrowRight);
                harness.step();
                let label = format!("Track {other} {button}");
                let node = harness.get_by_label(&label);
                if by_mouse {
                    node.click();
                } else {
                    node.click_accesskit();
                }
                steps(&mut harness, 60);
                let case = format!("{knob}, {button}, by mouse: {by_mouse}");
                assert!(stick_of(&harness, turned)? > before, "{case}");
                let names = row(&harness, 0)?.instrument.sounds().names();
                match button {
                    "duplicate sound" => assert_eq!(names.len(), 5, "{case}"),
                    "remove the sound" => {
                        assert_eq!(names.len(), 3, "{case}");
                        // The track with the knob goes on with its own sound.
                        let playing = row(&harness, if other == 1 { 2 } else { 0 })?;
                        assert_eq!(playing.sound_label(), turned, "{case}");
                    }
                    _ => {
                        let made = row(&harness, 0)?.instrument.made().ok_or("not made")?;
                        assert_eq!(made.tint, Tint::Forest, "{case}");
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn a_number_dragged_on_one_track_survives_a_key_on_another() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = two_open(folder.path())?;
    let before = stick_of(&harness, "Dry")?;
    slider(&harness, "Track 3 ping").focus();
    steps(&mut harness, 30);
    harness.key_press(egui::Key::ArrowRight);
    harness.step();
    // The change by the key counts while the number is held.
    let number = harness.get_by(|node| {
        node.role() != egui::Role::Slider && node.label().as_deref() == Some("Track 1 stick")
    });
    let place = number.rect().center();
    pointer(&mut harness, place, true);
    for step in 1..=10_u8 {
        let left = egui::vec2(f32::from(step) * -3.0, 0.0);
        harness.event(egui::Event::PointerMoved(place + left));
        harness.step();
    }
    steps(&mut harness, 30);
    pointer(&mut harness, place - egui::vec2(30.0, 0.0), false);
    assert!(stick_of(&harness, "Dry")? < before - 0.05);
    Ok(())
}

#[test]
fn two_knobs_of_one_sound_turned_on_two_tracks_both_count() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = two_open(folder.path())?;
    harness
        .state_mut()
        .model
        .set_sound(2, SoundChoice::builtin(0));
    steps(&mut harness, 5);
    let before = stick_of(&harness, "Dry")?;
    slider(&harness, "Track 3 stick").focus();
    steps(&mut harness, 30);
    harness.key_press(egui::Key::ArrowRight);
    harness.step();
    // A screen reader turns the other one at once, wherever the keyboard is.
    let (target_node, target_tree) = {
        let node = slider(&harness, "Track 1 ping");
        node.accesskit_node().locate()
    };
    harness.event(egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Increment,
            target_node,
            target_tree,
            data: None,
        },
    ));
    harness.step();
    assert!(stick_of(&harness, "Dry")? > before);
    let ping = slider(&harness, "Track 1 ping")
        .accesskit_node()
        .numeric_value();
    assert!(ping > Some(0.0), "{ping:?}");
    Ok(())
}

#[test]
fn a_click_on_a_button_for_my_instruments_never_does_what_another_would() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _menu, _host) = with_maker(Some(folder.path()))?;
    let label = "Track 1 save to my instruments";
    harness.get_by_label(label).click();
    steps(&mut harness, 60);
    let kept = harness.state().shelf.own().to_vec();
    assert_eq!(kept.len(), 1);
    // The change that the press ends makes "Replace Shaker" of this button. That
    // cannot be undone, and nobody asked for it.
    nudge(&mut harness)?;
    harness
        .get_by_label("Track 1 remove from my instruments")
        .click();
    steps(&mut harness, 60);
    assert_eq!(harness.state().shelf.own(), kept);
    let replace = harness.query_by_label("Track 1 replace shaker in my instruments");
    assert!(replace.is_some());
    Ok(())
}

#[test]
fn an_undo_in_a_name_field_does_not_bring_back_the_name_of_something_else() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    let click = |harness: &mut Shown, label: &str| {
        harness.get_by_label(label).click();
        steps(harness, 30);
    };
    let rename = |harness: &mut Shown, field: &str, name: &str| {
        click(harness, field);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        // egui notes the text there was when nothing was typed for a while.
        steps(harness, 70);
        harness.key_press(egui::Key::Backspace);
        harness.event(egui::Event::Text(name.into()));
        steps(harness, 100);
        harness.key_press(egui::Key::Enter);
        steps(harness, 5);
    };
    let undo_in = |harness: &mut Shown, field: &str| {
        click(harness, field);
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        steps(harness, 5);
    };
    click(&mut harness, "Track 1 duplicate sound");
    click(&mut harness, "Track 1 sound Dry");
    rename(&mut harness, "Track 1 sound name", "Wet");
    assert_eq!(
        row(&harness, 0)?.instrument.sounds().names(),
        ["Wet", "Dry 2"]
    );
    click(&mut harness, "Track 1 remove the sound");
    undo_in(&mut harness, "Track 1 sound name");
    assert_eq!(row(&harness, 0)?.instrument.sounds().names(), ["Dry 2"]);

    rename(&mut harness, "Track 1 instrument name", "Egg");
    click(&mut harness, "Track 1 instrument");
    click(&mut harness, "Make a copy of Egg…");
    assert_eq!(row(&harness, 0)?.instrument.name(), "Egg 2");
    undo_in(&mut harness, "Track 1 instrument name");
    assert_eq!(row(&harness, 0)?.instrument.name(), "Egg 2");

    // An emptied field goes back to the name there was when it was entered.
    rename(&mut harness, "Track 1 instrument name", "Pod");
    rename(&mut harness, "Track 1 instrument name", "");
    assert_eq!(row(&harness, 0)?.instrument.name(), "Pod");
    Ok(())
}

#[test]
fn a_request_for_a_track_that_is_gone_does_nothing() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _menu, host) = with_maker(Some(folder.path()))?;
    let before = harness.state().model.clone();
    let name = syzygy_document::instrument::Name::new("Egg")?;
    // No two tracks have the same id, so this one is not in the pattern.
    let tracks = four_tracks();
    let gone = tracks.rows.first().ok_or("no track")?;
    let choices = [Choice::Keep, Choice::KeepAs(name), Choice::Forget];
    let made = before.made_of(0).ok_or("no instrument")?;
    let requests = choices.map(|choice| Request::Shelf(gone.id, Arc::clone(&made), choice));
    for request in requests
        .into_iter()
        .chain([Request::LoadSound(crate::ui::SoundTarget::of(gone))])
    {
        let ctx = harness.ctx.clone();
        harness.state_mut().answer_request(request, &ctx);
    }
    assert_eq!(host.borrow().asked, []);
    assert_eq!(harness.state().model, before);
    assert_eq!(harness.state().shelf.own(), []);
    assert!(harness.state().shown().is_none());
    Ok(())
}

#[test]
fn the_press_that_ends_a_wrong_text_reaches_what_was_pressed() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    harness.get_by_label("Track 1 instrument name").focus();
    steps(&mut harness, 5);
    for _ in 0.."Shaker".len() {
        harness.key_press(egui::Key::Backspace);
        harness.step();
    }
    assert!(harness.query_by_label("a name is needed").is_some());
    click_at(&mut harness, "Track 1 duplicate sound");
    assert_eq!(row(&harness, 0)?.instrument.sounds().names().len(), 2);

    // The steps are below the notation and what is wrong with it.
    harness.get_by_label("Track 1 notation").focus();
    steps(&mut harness, 5);
    type_text(&mut harness, "?");
    // What is wrong moves the steps down.
    steps(&mut harness, 5);
    assert!(row(&harness, 0)?.notation_error.is_some());
    let steps_of =
        |harness: &Shown| -> Result<_, Box<dyn Error>> { Ok(row(harness, 0)?.cell.clone()) };
    let before = steps_of(&harness)?;
    click_at(&mut harness, "Track 1 step 1: accent");
    assert_ne!(steps_of(&harness)?, before);
    Ok(())
}

/// Clicks with the mouse, and holds it for some frames as a hand does.
fn click_at(harness: &mut Shown, label: &str) {
    let place = harness.get_by_label(label).rect().center();
    pointer(harness, place, true);
    pointer(harness, place, false);
}

#[test]
fn a_typed_knob_counts_when_a_screen_reader_closes_the_equalizer() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    click_at(&mut harness, "Track 1 equalizer");
    steps(&mut harness, 30);
    type_stick(&mut harness, "35");
    harness.get_by_label("Track 1 equalizer").click_accesskit();
    steps(&mut harness, 5);
    assert!((stick(&harness.state().model)? - 0.35).abs() < 1e-9);
    Ok(())
}

#[test]
fn the_arrow_keys_change_every_number() -> TestResult {
    let mut model = four_tracks();
    model.set_own_bpm(1, Some(syzygy_engine::Tempo::clamped(120)));
    row_mut(&mut model, 1)?.step = StepChoice::Tuplet {
        strokes: 3,
        beats: 2,
    };
    let mut harness = shown(quiet_for(model));
    for number in [
        TEMPO,
        "Track 2 own tempo BPM",
        "Track 2 tuplet steps",
        "Track 2 tuplet beats",
    ] {
        let before = harness.state().model.clone();
        harness.get_by_label(number).focus();
        steps(&mut harness, 3);
        harness.key_press(egui::Key::ArrowUp);
        steps(&mut harness, 3);
        harness.key_press(egui::Key::Tab);
        steps(&mut harness, 3);
        assert_ne!(harness.state().model, before, "{number}");
    }
    Ok(())
}

#[test]
fn a_typed_number_and_the_click_that_ends_it_are_two_steps_to_undo() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    type_text(&mut harness, "93");
    click_at(&mut harness, "Track 4 mute");
    assert!(row(&harness, 3)?.muted);
    harness.get_by_label("Undo").click();
    steps(&mut harness, 5);
    assert!(!row(&harness, 3)?.muted);
    assert_eq!(harness.state().model.bpm.bpm(), 93);
    Ok(())
}

#[test]
fn the_panel_does_not_close_on_a_knob_that_the_mouse_holds() -> TestResult {
    for button in [
        "Track 1 done with the instrument",
        "Track 1 edit the instrument",
    ] {
        let (mut harness, _menu, _host) = with_maker(None)?;
        harness.get_by_label(button).focus();
        steps(&mut harness, 30);
        let place = slider(&harness, "Track 1 stick").rect().center();
        let before = stick(&harness.state().model)?;
        pointer(&mut harness, place, true);
        harness.event(egui::Event::PointerMoved(place + egui::vec2(20.0, 0.0)));
        steps(&mut harness, 3);
        harness.get_by_label(button).click_accesskit();
        steps(&mut harness, 3);
        pointer(&mut harness, place + egui::vec2(20.0, 0.0), false);
        let moved = stick(&harness.state().model)? - before;
        assert!(moved.abs() > 0.1, "{button}");
        harness.get_by_label(button).click_accesskit();
        steps(&mut harness, 3);
        let name = harness.query_by_label("Track 1 instrument name");
        assert!(name.is_none(), "{button}");
    }
    Ok(())
}

#[test]
fn a_key_on_one_track_does_not_undo_a_later_drag_on_another() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = two_open(folder.path())?;
    harness
        .state_mut()
        .model
        .set_sound(2, SoundChoice::builtin(0));
    steps(&mut harness, 5);
    let before = stick_of(&harness, "Dry")?;
    slider(&harness, "Track 1 stick").focus();
    steps(&mut harness, 30);
    harness.key_press(egui::Key::ArrowRight);
    harness.step();
    let place = slider(&harness, "Track 3 stick").rect().center();
    pointer(&mut harness, place, true);
    pointer(&mut harness, place + egui::vec2(20.0, 0.0), false);
    steps(&mut harness, 60);
    assert!(stick_of(&harness, "Dry")? > before + 0.1);
    Ok(())
}

#[test]
fn a_screen_reader_takes_away_an_own_tempo_that_is_being_typed() -> TestResult {
    let mut model = four_tracks();
    model.set_own_bpm(1, Some(syzygy_engine::Tempo::clamped(120)));
    let mut harness = shown(quiet_for(model));
    harness.get_by_label("Track 2 own tempo BPM").click();
    steps(&mut harness, 5);
    type_text(&mut harness, "77");
    harness.get_by_label("Track 2 own tempo").click_accesskit();
    steps(&mut harness, 5);
    assert_eq!(row(&harness, 1)?.own_bpm, None);
    Ok(())
}

#[test]
fn a_menu_play_waits_for_the_last_digit_but_never_follows_a_new_output() -> TestResult {
    for (replace, delayed) in [(false, false), (true, false), (true, true)] {
        let (mut harness, menu, output, host) = with_menu();
        harness.get_by_label(TEMPO).click();
        steps(&mut harness, 5);
        type_text(&mut harness, "9");
        menu.send(MenuAction::TogglePlay)?;
        type_text(&mut harness, "3");
        let next = fake::output();
        if replace {
            output.borrow_mut().failed = true;
            if delayed {
                host.borrow_mut()
                    .outputs
                    .push_back(Err("offline".to_owned()));
                steps(&mut harness, 2);
                fake::advance(&host, RECONNECT_INTERVAL);
            }
            host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        }
        steps(&mut harness, 5);
        assert_eq!(harness.state().model.bpm.bpm(), 93);
        if replace {
            assert!(!calls(&output).contains(&Call::Play));
            assert!(!calls(&next).contains(&Call::Play));
            assert!(calls(&next).contains(&Call::Tempo(93)));
        } else {
            assert_eq!(calls(&output), [Call::Tempo(93), Call::Play]);
        }
    }
    Ok(())
}

#[test]
fn a_letter_typed_in_the_frame_of_a_menu_item_counts_first() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("groove.json");
    let (mut harness, menu, _host) = with_maker(None)?;
    assert!(harness.state_mut().save_to(&file));
    steps(&mut harness, 5);
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    type_text(&mut harness, "9");
    menu.send(MenuAction::Save)?;
    type_text(&mut harness, "3");
    steps(&mut harness, 5);
    assert_eq!(syzygy_document::storage::load(&file)?.bpm.bpm(), 93);
    Ok(())
}

#[test]
fn quitting_in_the_same_frame_as_the_last_digit_includes_it() -> TestResult {
    for digit in [
        Some(egui::Event::Text("3".into())),
        Some(egui::Event::Paste("3".into())),
        None,
    ] {
        let (mut harness, _menu, _host) = with_maker(None)?;
        harness.get_by_label(TEMPO).click();
        steps(&mut harness, 5);
        type_text(&mut harness, "9");
        if let Some(event) = digit {
            harness.event(event);
        } else {
            harness
                .get_by_label(TEMPO)
                .replace_selected_text_accesskit("3");
        }
        press_close(&mut harness);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        harness.run();
        assert_eq!(harness.state().pending_action(), Some(Then::Quit));
        assert_eq!(harness.state().model.bpm.bpm(), 93);
    }
    Ok(())
}

#[test]
fn a_typed_number_counts_when_the_window_is_closed() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _menu, _host) = with_maker(None)?;
    let file = folder.path().join("groove.json");
    assert!(harness.state_mut().save_to(&file));
    steps(&mut harness, 5);
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    type_text(&mut harness, "93");
    let field = harness
        .ctx
        .memory(egui::Memory::focused)
        .ok_or("no tempo field")?;
    press_close(&mut harness);
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert_eq!(harness.state().model.bpm.bpm(), 93);
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(harness.ctx.memory(egui::Memory::focused), Some(field));
    Ok(())
}

#[test]
fn a_press_in_the_field_that_is_typed_in_does_not_leave_it() -> TestResult {
    let (mut harness, _menu, _host) = with_maker(None)?;
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    type_text(&mut harness, "93");
    let field = harness.ctx.memory(egui::Memory::focused).ok_or("nowhere")?;
    let place = harness.ctx.read_response(field).ok_or("not drawn")?.rect;
    // It puts the cursor somewhere, and does not end the typing.
    pointer(&mut harness, place.center(), true);
    pointer(&mut harness, place.center(), false);
    assert_eq!(harness.state().model.bpm.bpm(), 100);
    harness.get_by_label(TEMPO).click_accesskit();
    steps(&mut harness, 5);
    assert_eq!(harness.state().model.bpm.bpm(), 100);
    assert_eq!(harness.ctx.memory(egui::Memory::focused), Some(field));
    Ok(())
}

fn audible_maker() -> Result<(Shown, fake::SharedOutput, SharedHost), Box<dyn Error>> {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let (app, output, host) = with_sound_for(model);
    let mut harness = shown(app);
    harness.get_by_label("Track 1 edit the instrument").click();
    steps(&mut harness, 30);
    Ok((harness, output, host))
}

fn makes_sound(call: &Call) -> bool {
    matches!(call, Call::Play | Call::Strike(..) | Call::Click)
}

/// Leave the first frame with the new device to the caller.
fn replace_output(
    harness: &mut Shown,
    old: &fake::SharedOutput,
    host: &SharedHost,
    delayed: bool,
) -> fake::SharedOutput {
    old.borrow_mut().failed = true;
    if delayed {
        host.borrow_mut()
            .outputs
            .push_back(Err("offline".to_owned()));
        steps(harness, 2);
        fake::advance(host, RECONNECT_INTERVAL);
    }
    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    next
}

#[test]
fn listen_keeps_the_keyboard_but_only_a_fresh_space_reaches_the_new_device() -> TestResult {
    for delayed in [false, true] {
        for held in [false, true] {
            let (mut harness, old, host) = audible_maker()?;
            let listen = "Track 1 listen";
            harness.get_by_label(listen).focus();
            steps(&mut harness, 3);
            if held {
                harness.key_down(egui::Key::Space);
                steps(&mut harness, 3);
                assert!(
                    calls(&old)
                        .iter()
                        .any(|call| matches!(call, Call::Strike(0, _)))
                );
            }

            let next = replace_output(&mut harness, &old, &host, delayed);
            harness.step();
            if held {
                // A repeat is still the press from the old device.
                harness.key_down(egui::Key::Space);
                steps(&mut harness, 2);
                harness.key_up(egui::Key::Space);
                steps(&mut harness, 2);
            }
            assert!(!calls(&next).iter().any(makes_sound));

            harness.key_press(egui::Key::Space);
            steps(&mut harness, 4);
            let sent: Vec<_> = calls(&next).into_iter().filter(makes_sound).collect();
            assert!(
                matches!(sent.as_slice(), [Call::Strike(0, _)]),
                "delayed={delayed} held={held} {sent:?}"
            );
            assert!(harness.get_by_label(listen).accesskit_node().is_focused());
        }
    }
    Ok(())
}

#[test]
fn a_new_device_ignores_old_play_and_listen_presses_until_a_fresh_one() -> TestResult {
    for label in ["Play", "Track 1 listen"] {
        for delayed in [false, true] {
            let (mut harness, old, host) = audible_maker()?;
            let button = harness.get_by_label(label);
            let pos = button.rect().center();
            let reader = delayed_click(button);
            harness
                .input_mut()
                .events
                .extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
            harness.step();

            let next = replace_output(&mut harness, &old, &host, delayed);
            harness.step();
            harness.input_mut().events.push(mouse_button(pos, false));
            steps(&mut harness, 3);
            assert!(!calls(&next).iter().any(makes_sound), "held {label}");
            harness.event(reader);
            steps(&mut harness, 3);
            assert!(!calls(&next).iter().any(makes_sound), "late {label}");
            harness.get_by_label(label).click_accesskit();
            steps(&mut harness, 3);
            assert!(calls(&next).iter().any(makes_sound), "fresh {label}");
        }
    }
    Ok(())
}

#[test]
fn a_press_queued_behind_the_last_digit_commits_the_knob_silently_on_reconnect() -> TestResult {
    for label in ["Play", "Track 1 listen"] {
        for reader in [false, true] {
            let (mut harness, old, host) = audible_maker()?;
            type_stick(&mut harness, "3");
            let button = harness.get_by_label(label);
            let pos = button.rect().center();
            let click = delayed_click(button);
            let events = &mut harness.input_mut().events;
            events.push(egui::Event::Text("5".into()));
            if reader {
                events.push(click);
            } else {
                events.extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
            }
            let next = fake::output();
            old.borrow_mut().failed = true;
            host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
            steps(&mut harness, 2);
            if !reader {
                harness.input_mut().events.push(mouse_button(pos, false));
            }
            steps(&mut harness, 5);
            assert!((stick(&harness.state().model)? - 0.35).abs() < 1e-9);
            assert!(
                !calls(&next).iter().any(makes_sound),
                "{label}, reader={reader}"
            );
            harness.get_by_label(label).click();
            steps(&mut harness, 5);
            assert!(calls(&next).iter().any(makes_sound), "fresh {label}");
        }
    }
    Ok(())
}

#[test]
fn a_space_behind_an_edit_stays_with_its_device() {
    use super::test_support::space_bar;

    for fresh in [false, true] {
        let (app, old, host) = with_sound();
        let mut harness = shown(app);
        harness.get_by_label(TEMPO).click();
        steps(&mut harness, 5);
        type_text(&mut harness, "9");
        let press = delayed_click(harness.get_by_label("Play"));
        let events = &mut harness.input_mut().events;
        events.extend([egui::Event::Text("3".into()), press]);
        if !fresh {
            events.push(space_bar());
        }
        let next = fake::output();
        old.borrow_mut().failed = true;
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        harness.step();
        if fresh {
            harness.input_mut().events.push(space_bar());
        }
        steps(&mut harness, 4);
        assert_eq!(harness.state().model.bpm.bpm(), 93);
        assert_eq!(calls(&next).contains(&Call::Play), fresh, "fresh={fresh}");
    }
}

#[test]
fn a_press_on_the_covered_play_button_cannot_start_after_cancel() {
    let (app, output, _) = with_sound();
    let mut harness = shown(app);
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    steps(&mut harness, 4);
    harness.get_by_label("Unsaved changes");
    let play = delayed_click(harness.get_by_label("Play"));
    harness.get_by_label("Cancel").click_accesskit();
    steps(&mut harness, 4);
    assert_eq!(harness.state().window.phase, Phase::Editing);
    output.borrow_mut().calls.clear();
    harness.input_mut().events.push(play);
    steps(&mut harness, 3);
    assert!(!calls(&output).iter().any(makes_sound));
    harness.get_by_label("Play").click_accesskit();
    steps(&mut harness, 3);
    assert_eq!(calls(&output).iter().filter(|c| makes_sound(c)).count(), 1);
}

#[test]
fn pressing_listen_while_playing_can_finish_a_knob_and_request_one_stroke() -> TestResult {
    let (mut harness, output, _) = audible_maker()?;
    output.borrow_mut().transport = Transport::Playing;
    steps(&mut harness, 3);
    type_stick(&mut harness, "35");
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 1 listen").click();
    steps(&mut harness, 6);
    assert!((stick(&harness.state().model)? - 0.35).abs() < 1e-9);
    assert_eq!(
        calls(&output)
            .iter()
            .filter(|c| matches!(c, Call::Strike(0, syzygy_engine::Step::Accent)))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn the_first_press_on_the_new_device_is_not_lost_to_an_old_one() -> TestResult {
    for label in ["Play", "Track 1 listen"] {
        for (old_mouse, new_mouse) in [(false, false), (false, true), (true, false)] {
            let (mut harness, old, host) = audible_maker()?;
            // The replacement really is shown before the deferred press arrives.
            harness
                .ctx
                .options_mut(|opt| opt.max_passes = std::num::NonZeroUsize::MIN);
            harness.get_by_label(TEMPO).click();
            steps(&mut harness, 5);
            type_text(&mut harness, "9");
            let button = harness.get_by_label(label);
            let pos = button.rect().center();
            let press = delayed_click(button);
            let events = &mut harness.input_mut().events;
            events.push(egui::Event::Text("3".into()));
            if old_mouse {
                events.extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
            } else {
                events.push(press);
            }
            let next = fake::output();
            old.borrow_mut().failed = true;
            host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
            harness.step();
            assert!(!calls(&next).iter().any(makes_sound));
            let fresh = harness.get_by_label(label);
            if new_mouse {
                fresh.click();
            } else {
                fresh.click_accesskit();
            }
            harness.step();
            if old_mouse {
                harness.input_mut().events.push(mouse_button(pos, false));
            }
            steps(&mut harness, 5);
            assert_eq!(harness.state().model.bpm.bpm(), 93);
            let played = calls(&next)
                .into_iter()
                .filter(makes_sound)
                .collect::<Vec<_>>();
            assert_eq!(
                played.len(),
                1,
                "{label}, old mouse={old_mouse}, new mouse={new_mouse}, {played:?}"
            );
            assert_eq!(played.contains(&Call::Play), label == "Play");
        }
    }
    Ok(())
}

/// The last digit and a press arrive on the output that is being replaced.
/// Return after that pass, with the press waiting for the digit to count.
fn replace_after_digit(
    digit: &str,
    presses: impl FnOnce(&Shown) -> Vec<egui::Event>,
) -> (Shown, fake::SharedOutput) {
    let (app, old, host) = with_sound();
    let mut harness = shown(app);
    harness
        .ctx
        .options_mut(|opt| opt.max_passes = std::num::NonZeroUsize::MIN);
    harness.get_by_label(TEMPO).click();
    steps(&mut harness, 5);
    let events = presses(&harness);
    harness
        .input_mut()
        .events
        .push(egui::Event::Text(digit.into()));
    harness.input_mut().events.extend(events);
    let next = fake::output();
    old.borrow_mut().failed = true;
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    harness.step();
    (harness, next)
}

#[test]
fn holding_space_through_a_reconnect_cannot_play_until_a_fresh_press() {
    use super::test_support::space_bar;
    let (mut harness, next) = replace_after_digit("93", |window| {
        vec![delayed_click(window.get_by_label("Play")), space_bar()]
    });
    steps(&mut harness, 4);
    assert_eq!(harness.state().model.bpm.bpm(), 93);
    assert!(!calls(&next).contains(&Call::Play));
    harness.key_down(egui::Key::Space);
    harness.step();
    assert!(!calls(&next).contains(&Call::Play));
    harness.key_up(egui::Key::Space);
    harness.step();
    harness.key_press(egui::Key::Space);
    steps(&mut harness, 3);
    assert!(calls(&next).contains(&Call::Play));
}

#[test]
fn enter_cannot_revive_an_old_click_on_play() {
    use super::test_support::key_down;
    let (mut harness, next) = replace_after_digit("93", |window| {
        let pos = window.get_by_label("Play").rect().center();
        vec![
            egui::Event::PointerMoved(pos),
            mouse_button(pos, true),
            mouse_button(pos, false),
            key_down(egui::Key::Enter),
        ]
    });
    steps(&mut harness, 4);
    assert_eq!(harness.state().model.bpm.bpm(), 93);
    assert!(!calls(&next).contains(&Call::Play));
}

#[test]
fn a_new_mouse_down_cannot_authorise_the_preceding_release() {
    for label in ["Play", TEMPO] {
        let (mut harness, next) = replace_after_digit("93", |window| {
            let pos = window.get_by_label("Play").rect().center();
            vec![egui::Event::PointerMoved(pos), mouse_button(pos, true)]
        });
        harness.step();
        assert_eq!(harness.state().model.bpm.bpm(), 93);
        let old = harness.get_by_label("Play").rect().center();
        let fresh = harness.get_by_label(label).rect().center();
        harness.input_mut().events.extend([
            mouse_button(old, false),
            egui::Event::PointerMoved(fresh),
            mouse_button(fresh, true),
        ]);
        harness.step();
        assert!(!calls(&next).contains(&Call::Play), "{label}");
        harness.input_mut().events.push(mouse_button(fresh, false));
        steps(&mut harness, 4);
        assert_eq!(calls(&next).contains(&Call::Play), label == "Play");
    }
}

#[test]
fn a_second_edit_on_the_new_device_keeps_its_own_play_press() {
    let (mut harness, next) = replace_after_digit("9", |window| {
        vec![delayed_click(window.get_by_label(TEMPO))]
    });
    let pos = harness.get_by_label("Play").rect().center();
    harness.input_mut().events.extend([
        egui::Event::Text("3".into()),
        egui::Event::PointerMoved(pos),
        mouse_button(pos, true),
    ]);
    harness.step();
    harness.input_mut().events.push(mouse_button(pos, false));
    steps(&mut harness, 4);
    assert_eq!(harness.state().model.bpm.bpm(), 93);
    assert!(calls(&next).contains(&Call::Play));
}

#[test]
fn a_replace_press_expires_after_a_knob_is_finished_by_a_different_click() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _menu, _host) = with_maker(Some(folder.path()))?;
    harness
        .get_by_label("Track 1 save to my instruments")
        .click();
    steps(&mut harness, 15);
    harness.get_by_label("Track 1 colour forest").click();
    steps(&mut harness, 15);
    let saved = std::fs::read(folder.path().join("instruments.json"))?;
    let replace = "Track 1 replace shaker in my instruments";
    let stale = delayed_click(harness.get_by_label(replace));
    type_stick(&mut harness, "29");
    harness.get_by_label("Track 1 listen").click();
    steps(&mut harness, 6);
    assert!((stick(&harness.state().model)? - 0.29).abs() < 1e-9);
    harness.event(stale);
    steps(&mut harness, 5);
    assert!(std::fs::read(folder.path().join("instruments.json"))? == saved);
    harness.get_by_label(replace).click_accesskit();
    steps(&mut harness, 5);
    assert!(std::fs::read(folder.path().join("instruments.json"))? != saved);
    Ok(())
}

#[test]
fn saving_a_sound_includes_the_last_letter_of_its_name() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, _, _) = with_maker(Some(folder.path()))?;
    harness.get_by_label("Track 1 sound name").click();
    steps(&mut harness, 5);
    harness.key_press(egui::Key::End);
    steps(&mut harness, 3);
    let save = delayed_click(harness.get_by_label("Track 1 save to my instruments"));
    harness
        .input_mut()
        .events
        .extend([egui::Event::Text("X".into()), save]);
    steps(&mut harness, 5);
    assert_eq!(row(&harness, 0)?.selected_sound().name.as_str(), "DryX");
    let saved = harness.state().shelf.own().first().ok_or("lost Save")?;
    assert_eq!(saved.sounds.get(0).name.as_str(), "DryX");
    Ok(())
}

#[test]
fn muting_with_a_screen_reader_gives_a_typed_number_its_own_undo_step() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount, Tempo};
    let mut start = four_tracks();
    start.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
    row_mut(&mut start, 0)?.swing = Some(start.swing);
    let swing = Swing::Sixteenth(SwingAmount::new(71).ok_or("amount")?);
    for label in [
        TEMPO,
        "Pattern swing percentage",
        "Track 1 swing percentage",
    ] {
        let mut h = shown(quiet_for(start.clone()));
        let mut typed = start.clone();
        match label {
            TEMPO => typed.bpm = Tempo::new(71)?,
            "Pattern swing percentage" => typed.swing = swing,
            _ => row_mut(&mut typed, 0)?.swing = Some(swing),
        }
        let mut muted = typed.clone();
        row_mut(&mut muted, 0)?.muted = true;
        h.get_by_label(label).click();
        h.run();
        type_text(&mut h, "7");
        let click = delayed_click(h.get_by_label("Track 1 mute"));
        h.input_mut()
            .events
            .extend([egui::Event::Text("1".into()), click]);
        h.run();
        assert_eq!(h.state().model, muted, "{label}");
        for (button, expected) in [
            ("Undo", &typed),
            ("Undo", &start),
            ("Redo", &typed),
            ("Redo", &muted),
        ] {
            h.get_by_label(button).click_accesskit();
            h.run();
            assert_eq!(&h.state().model, expected, "{label} {button}");
        }
    }
    Ok(())
}

#[test]
fn a_quick_mute_and_a_typed_number_are_two_steps_to_undo() -> TestResult {
    let mut h = shown(quiet_for(four_tracks()));
    h.get_by_label(TEMPO).click();
    h.run();
    type_text(&mut h, "93");
    let at = h.get_by_label("Track 1 mute").rect().center();
    quick_click(&mut h, at);
    h.run();
    assert!(row(&h, 0)?.muted);
    h.get_by_label("Undo").click();
    h.run();
    assert!(!row(&h, 0)?.muted);
    assert_eq!(h.state().model.bpm.bpm(), 93);
    Ok(())
}

#[test]
fn a_reader_finishing_a_knob_with_play_or_listen_hears_only_that_action() -> TestResult {
    for (label, wanted) in [
        ("Play", Call::Play),
        (
            "Track 1 listen",
            Call::Strike(0, syzygy_engine::Step::Accent),
        ),
    ] {
        let (mut harness, output, _) = audible_maker()?;
        type_stick(&mut harness, "35");
        output.borrow_mut().calls.clear();
        harness.get_by_label(label).click_accesskit();
        steps(&mut harness, 6);
        assert!((stick(&harness.state().model)? - 0.35).abs() < 1e-9);
        let sounds: Vec<_> = calls(&output).into_iter().filter(makes_sound).collect();
        assert_eq!(sounds, [wanted], "{label}");
    }
    Ok(())
}

#[test]
fn opening_retires_input_queued_behind_a_field_commit() -> TestResult {
    for (held, with_text, pointer) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, false),
        (false, true, true),
        (true, true, true),
    ] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("other.json");
        let (mut h, menu, output, host) = with_menu();
        h.run();
        h.get_by_label(TEMPO).click();
        h.run();
        let mut next = h.state().model.clone();
        next.bpm = super::test_support::tempo(137);
        syzygy_document::storage::save(&path, &next)?;
        answer(&host, path);
        menu.send(MenuAction::Open)?;
        if pointer {
            let at = h.get_by_label("Play").rect().center();
            quick_click(&mut h, at);
        } else {
            let play = delayed_click(h.get_by_label("Play"));
            h.input_mut().events.push(play);
        }
        let space = super::test_support::space_bar();
        let mut release = space.clone();
        if let egui::Event::Key { pressed, .. } = &mut release {
            *pressed = false;
        }
        h.input_mut().events.push(space);
        if with_text {
            // A physical Space can deliver both a key and printable text.
            h.input_mut().events.push(egui::Event::Text(" ".into()));
        }
        if !held {
            h.event(release);
        }
        h.run();
        assert_eq!(h.state().model, next);
        assert!(!calls(&output).iter().any(makes_sound));
        if held {
            h.key_down(egui::Key::Space);
            h.step();
            assert!(!calls(&output).iter().any(makes_sound));
            h.key_up(egui::Key::Space);
            h.run();
        }
        h.key_press(egui::Key::Space);
        h.run();
        assert!(calls(&output).contains(&Call::Play));
    }
    Ok(())
}

#[test]
fn quit_sees_the_mute_queued_behind_a_field_commit() -> TestResult {
    let (mut h, menu, _, _) = with_menu();
    h.run();
    h.get_by_label(TEMPO).click();
    h.run();
    let mute = delayed_click(h.get_by_label("Track 1 mute"));
    h.input_mut().events.push(mute);
    menu.send(MenuAction::Quit)?;
    h.run();
    assert_eq!(h.state().pending_action(), Some(Then::Quit));
    assert!(h.state().is_edited());
    Ok(())
}

#[test]
fn the_slider_press_after_typing_has_its_own_undo_step() -> TestResult {
    let (mut h, _, _, _) = with_menu();
    h.run();
    h.get_by_label(TEMPO).click();
    h.run();
    type_text(&mut h, "93");
    let before = row(&h, 0)?.strip.volume;
    let at = slider(&h, "Track 1 volume").rect().center() - egui::vec2(20.0, 0.0);
    quick_click(&mut h, at);
    h.run();
    assert_eq!(h.state().model.bpm.bpm(), 93);
    assert_ne!(row(&h, 0)?.strip.volume, before);
    h.get_by_label("Undo").click();
    h.run();
    assert_eq!(row(&h, 0)?.strip.volume, before);
    assert_eq!(h.state().model.bpm.bpm(), 93);
    Ok(())
}

#[test]
fn file_commands_include_the_mute_queued_behind_a_field_commit() -> TestResult {
    use crate::menu::Export;
    use syzygy_document::exports::MidiFile;

    let dir = tempfile::tempdir()?;
    for action in [
        MenuAction::Save,
        MenuAction::SaveAs,
        MenuAction::Export(Export::Midi),
    ] {
        let path = dir.path().join(format!("{action:?}"));
        let (mut h, menu, _, host) = with_menu();
        h.run();
        if action == MenuAction::Save {
            assert!(h.state_mut().save_to(&path));
        } else {
            answer(&host, path.clone());
        }
        h.get_by_label(TEMPO).click();
        h.run();
        type_text(&mut h, "9");
        let mute = delayed_click(h.get_by_label("Track 1 mute"));
        h.input_mut()
            .events
            .extend([egui::Event::Text("3".into()), mute]);
        h.step();
        menu.send(action)?;
        h.run();
        assert_eq!(host.borrow().asked.is_empty(), action == MenuAction::Save);
        let model = &h.state().model;
        assert_eq!(model.bpm.bpm(), 93);
        assert!(row(&h, 0)?.muted);
        if matches!(action, MenuAction::Export(_)) {
            fake::run_jobs(&host);
            let mut expected = Vec::new();
            MidiFile::of(model)?.write(&mut expected)?;
            assert_eq!(std::fs::read(path)?, expected);
        } else {
            assert_eq!(syzygy_document::storage::load(&path)?, *model, "{action:?}");
            assert!(!h.state().is_edited());
        }
    }
    Ok(())
}

#[test]
fn menu_play_and_undo_follow_the_mute_queued_behind_a_field_commit() -> TestResult {
    for action in [MenuAction::TogglePlay, MenuAction::Undo] {
        let (mut h, menu, output, _) = with_menu();
        h.run();
        h.get_by_label(TEMPO).click();
        h.run();
        type_text(&mut h, "93");
        output.borrow_mut().calls.clear();
        let mute = delayed_click(h.get_by_label("Track 1 mute"));
        h.input_mut().events.push(mute);
        menu.send(action)?;
        h.run();
        assert_eq!(h.state().model.bpm.bpm(), 93);
        assert_eq!(row(&h, 0)?.muted, action == MenuAction::TogglePlay);
        if action == MenuAction::TogglePlay {
            let sent = calls(&output);
            assert!(
                matches!(sent.as_slice(),
                    [Call::Tempo(93), Call::TrackStrip(0, strip), Call::Play]
                    if strip.gain() < f32::EPSILON
                ),
                "{sent:?}"
            );
        }
    }
    Ok(())
}

const MID: &str = "Master equalizer mid";

fn typing_mid_band() -> Shown {
    let (mut h, _, _, _) = with_menu();
    h.run();
    h.get_by(|node| node.role() != egui::Role::Slider && node.label().as_deref() == Some(MID))
        .click();
    h.run();
    type_text(&mut h, "6");
    assert!(h.state().model.master.eq.is_flat());
    h
}

#[test]
fn raw_pointer_on_a_disabled_reset_cannot_discard_the_number_it_commits() {
    let mut h = typing_mid_band();
    let at = h.get_by_label("Reset master equalizer").rect().center();
    quick_click(&mut h, at);
    steps(&mut h, 7);
    assert_eq!(h.state().model.master.eq.mid, 6);
    h.get_by_label("Reset master equalizer").click();
    h.run();
    assert!(h.state().model.master.eq.is_flat());
}

#[test]
fn raw_pointer_drag_after_typing_stays_on_the_first_track_for_one_undo() -> TestResult {
    for field in [TEMPO, "Track 1 notation"] {
        let (mut h, _, _, _) = with_menu();
        h.run();
        h.get_by_label(field).click();
        h.run();
        if field == TEMPO {
            type_text(&mut h, "93");
        }
        let first = row(&h, 0)?.strip.volume;
        let second = row(&h, 1)?.strip.volume;
        let start = slider(&h, "Track 1 volume").rect().center() - egui::vec2(20.0, 0.0);
        let end = slider(&h, "Track 2 volume").rect().center();
        h.input_mut()
            .events
            .extend([egui::Event::PointerMoved(start), mouse_button(start, true)]);
        h.step();
        h.event(egui::Event::PointerMoved(end));
        steps(&mut h, 4);
        h.event(mouse_button(end, false));
        h.run();
        assert_eq!(row(&h, 1)?.strip.volume, second, "{field}");
        assert_ne!(row(&h, 0)?.strip.volume, first, "{field}");
        h.get_by_label("Undo").click();
        h.run();
        assert_eq!(row(&h, 0)?.strip.volume, first, "{field}");
        if field == TEMPO {
            assert_eq!(h.state().model.bpm.bpm(), 93);
        }
    }
    Ok(())
}

#[test]
fn a_save_requested_with_the_last_digit_waits_for_the_slider_press() -> TestResult {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("saved.json");
    let (mut h, menu, _, host) = with_menu();
    h.run();
    h.get_by_label(TEMPO).click();
    h.run();
    type_text(&mut h, "9");
    let before = row(&h, 0)?.strip.volume;
    let at = slider(&h, "Track 1 volume").rect().center();
    h.input_mut().events.push(egui::Event::Text("3".into()));
    quick_click(&mut h, at);
    answer(&host, path.clone());
    menu.send(MenuAction::Save)?;
    steps(&mut h, 8);
    assert_eq!(h.state().model.bpm.bpm(), 93);
    assert_ne!(row(&h, 0)?.strip.volume, before);
    assert_eq!(syzygy_document::storage::load(&path)?, h.state().model);
    Ok(())
}

#[test]
fn open_cannot_overtake_a_save_as_waiting_for_a_click() -> TestResult {
    use crate::host::FileRequest;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("saved.json");
    let other = dir.path().join("other.json");
    let (mut h, menu, _, host) = with_menu();
    h.run();
    let mut next = h.state().model.clone();
    next.bpm = super::test_support::tempo(137);
    syzygy_document::storage::save(&other, &next)?;
    h.get_by_label(TEMPO).click();
    h.run();
    answer(&host, path.clone());
    answer(&host, other);
    let mute = delayed_click(h.get_by_label("Track 1 mute"));
    h.input_mut().events.push(mute);
    menu.send(MenuAction::SaveAs)?;
    menu.send(MenuAction::Open)?;
    steps(&mut h, 8);
    assert_eq!(
        host.borrow().asked,
        [FileRequest::SavePattern, FileRequest::OpenPattern]
    );
    let saved = syzygy_document::storage::load(&path)?;
    assert!(saved.rows.first().is_some_and(|track| track.muted));
    assert_eq!(h.state().model, next);
    Ok(())
}

#[test]
fn a_drag_on_the_same_equalizer_band_can_be_undone_back_to_the_typed_number() {
    let mut h = typing_mid_band();
    let at = slider(&h, MID).rect().center() - egui::vec2(20.0, 0.0);
    quick_click(&mut h, at);
    steps(&mut h, 8);
    assert!(h.state().model.master.eq.mid < 0);
    for expected in [6, 0] {
        h.get_by_label("Undo").click();
        h.run();
        assert_eq!(h.state().model.master.eq.mid, expected);
    }
}

#[test]
fn a_play_retry_waits_for_the_stop_or_mute_that_finishes_typing() -> TestResult {
    enum Click {
        Batched,
        Split,
        Reader,
    }
    for label in ["Stop", "Track 1 mute"] {
        for click in [Click::Batched, Click::Split, Click::Reader] {
            let (mut h, menu, output, host) = with_menu();
            h.run();
            output.borrow_mut().queue = fake::Queue::Full(100);
            menu.send(MenuAction::TogglePlay)?;
            h.run();
            assert_eq!(calls(&output), [] as [Call; 0]);
            assert!(h.state().audio.retry_wait(host.borrow().clock).is_some());
            h.get_by_label(TEMPO).click();
            h.run();
            type_text(&mut h, "93");
            output.borrow_mut().queue = fake::Queue::Open;
            fake::advance(&host, crate::audio_link::RETRY_INTERVAL);
            let button = h.get_by_label(label);
            let at = button.rect().center();
            match click {
                Click::Batched => quick_click(&mut h, at),
                Click::Split => {
                    // The queue opens on mouse-down, without a prior hover frame.
                    h.drag_at(at);
                    steps(&mut h, 2);
                    assert!(!calls(&output).contains(&Call::Play));
                    h.drop_at(at);
                }
                Click::Reader => {
                    let event = delayed_click(button);
                    h.input_mut().events.push(event);
                }
            }
            steps(&mut h, 5);
            assert_eq!(h.state().model.bpm.bpm(), 93);
            let sent = calls(&output);
            if label == "Stop" {
                assert!(sent.contains(&Call::Stop), "{sent:?}");
                assert!(!sent.contains(&Call::Play), "{sent:?}");
            } else {
                assert!(
                    matches!(sent.as_slice(),
                        [Call::Tempo(93), Call::TrackStrip(0, strip), Call::Play]
                        if strip.gain() < f32::EPSILON
                    ),
                    "{sent:?}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn a_new_stop_or_mute_in_the_same_frame_as_a_release_still_precedes_play() -> TestResult {
    for label in ["Stop", "Track 1 mute"] {
        let (mut h, menu, output, host) = with_menu();
        h.run();
        output.borrow_mut().queue = fake::Queue::Full(100);
        menu.send(MenuAction::TogglePlay)?;
        h.run();
        let outside = egui::pos2(1.0, 1.0);
        h.drag_at(outside);
        h.step();
        assert!(h.state().audio.retry_wait(host.borrow().clock).is_some());
        let at = h.get_by_label(label).rect().center();
        output.borrow_mut().queue = fake::Queue::Open;
        fake::advance(&host, crate::audio_link::RETRY_INTERVAL);
        h.input_mut().events.extend([
            mouse_button(outside, false),
            egui::Event::PointerMoved(at),
            mouse_button(at, true),
        ]);
        h.step();
        h.drop_at(at);
        steps(&mut h, 5);
        let sent = calls(&output);
        if label == "Stop" {
            assert_eq!(sent, [Call::Stop]);
        } else {
            assert!(
                matches!(sent.as_slice(),
                    [Call::TrackStrip(0, strip), Call::Play] if strip.gain() < f32::EPSILON
                ),
                "{sent:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn the_first_digit_can_arrive_with_the_click_on_a_number() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount, Tempo};
    for (field, first, rest, expected) in [
        (TEMPO, "1", "70", (170, 100, 60, 60)),
        (TEMPO, "7", "0", (70, 100, 60, 60)),
        ("Track 1 own tempo BPM", "7", "1", (100, 71, 60, 60)),
        ("Pattern swing percentage", "7", "1", (100, 100, 71, 60)),
        ("Track 1 swing percentage", "7", "1", (100, 100, 60, 71)),
    ] {
        let mut model = Model {
            swing: Swing::Eighth(SwingAmount::DEFAULT),
            ..Model::default()
        };
        model.set_own_bpm(0, Some(Tempo::new(100)?));
        row_mut(&mut model, 0)?.swing = Some(Swing::Sixteenth(SwingAmount::DEFAULT));
        let (app, output, _) = with_sound_for(model);
        let mut h = shown(app);
        output.borrow_mut().calls.clear();
        let at = h.get_by_label(field).rect().center();
        quick_click(&mut h, at);
        h.input_mut().events.push(egui::Event::Text(first.into()));
        h.step();
        type_text(&mut h, rest);
        h.key_press(egui::Key::Enter);
        h.run();
        let model = &h.state().model;
        let track = row(&h, 0)?;
        assert_eq!(model.bpm.bpm(), expected.0, "{field}");
        assert_eq!(track.own_bpm, Some(Tempo::new(expected.1)?), "{field}");
        assert_eq!(
            model.swing,
            Swing::Eighth(SwingAmount::new(expected.2).ok_or("pattern")?),
            "{field}"
        );
        assert_eq!(
            track.swing,
            Some(Swing::Sixteenth(
                SwingAmount::new(expected.3).ok_or("track")?
            )),
            "{field}"
        );
        let tempos: Vec<_> = calls(&output)
            .into_iter()
            .filter_map(|call| match call {
                Call::Tempo(t) => Some(t),
                _ => None,
            })
            .collect();
        if field == TEMPO {
            assert_eq!(tempos, [expected.0]);
        } else {
            assert_eq!(tempos, [] as [u16; 0]);
        }
    }
    Ok(())
}

#[test]
fn a_new_number_takes_only_text_after_release_and_before_save() -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tempo.json");
    let (mut h, menu, _, host) = with_menu();
    h.run();
    let at = h.get_by_label(TEMPO).rect().center();
    h.input_mut()
        .events
        .extend([egui::Event::PointerMoved(at), mouse_button(at, true)]);
    h.step();
    h.input_mut().events.extend([
        egui::Event::Text("2".into()),
        mouse_button(at, false),
        egui::Event::Paste("13".into()),
        egui::Event::Text("7".into()),
    ]);
    answer(&host, file.clone());
    menu.send(MenuAction::SaveAs)?;
    h.step();
    assert!(!file.exists());
    h.step();
    h.run();
    assert_eq!(syzygy_document::storage::load(&file)?.bpm.bpm(), 137);
    assert!(!h.state().is_edited());
    Ok(())
}

#[test]
fn the_number_beside_a_slider_takes_the_first_digit_too() {
    for label in ["Master volume", MID] {
        let (mut h, _, _, _) = with_menu();
        h.run();
        let at = h
            .get_by(|node| {
                node.role() != egui::Role::Slider && node.label().as_deref() == Some(label)
            })
            .rect()
            .center();
        quick_click(&mut h, at);
        h.input_mut().events.push(egui::Event::Text("1".into()));
        h.step();
        type_text(&mut h, "1");
        h.key_press(egui::Key::Enter);
        steps(&mut h, 5);
        let master = h.state().model.master;
        if label == MID {
            assert_eq!(master.eq.mid, 11);
        } else {
            assert_eq!(master.volume.percent(), 11);
        }
    }
}

#[test]
fn an_immediate_reader_click_observes_the_new_tempo_once() {
    for reader in [false, true] {
        let (mut h, _, output, _) = with_menu();
        h.run();
        if reader {
            let press = delayed_click(h.get_by_label(TEMPO));
            h.input_mut().events.push(press);
        } else {
            let at = h.get_by_label(TEMPO).rect().center();
            quick_click(&mut h, at);
        }
        let play = delayed_click(h.get_by_label("Play"));
        h.input_mut()
            .events
            .extend([egui::Event::Text("137".into()), play]);
        steps(&mut h, 8);
        let sent = calls(&output);
        assert!(
            matches!(sent.as_slice(), [Call::Tempo(137), Call::Play]),
            "reader={reader} {sent:?}"
        );
    }
}

#[test]
fn the_first_number_survives_a_second_click_in_the_same_batch() -> TestResult {
    let (mut h, _, _, _) = with_menu();
    h.run();
    let tempo = h.get_by_label(TEMPO).rect().center();
    let mute = h.get_by_label("Track 1 mute").rect().center();
    quick_click(&mut h, tempo);
    h.input_mut().events.push(egui::Event::Text("137".into()));
    quick_click(&mut h, mute);
    steps(&mut h, 8);
    assert_eq!(h.state().model.bpm.bpm(), 137);
    assert!(row(&h, 0)?.muted);
    Ok(())
}

#[test]
fn moving_after_a_click_cannot_redirect_the_first_number() {
    let (mut h, _, output, _) = with_menu();
    h.run();
    let tempo = h.get_by_label(TEMPO).rect().center();
    let play = h.get_by_label("Play").rect().center();
    quick_click(&mut h, tempo);
    h.input_mut().events.extend([
        egui::Event::PointerMoved(play),
        egui::Event::Text("137".into()),
    ]);
    steps(&mut h, 8);
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(h.state().model.bpm.bpm(), 137);
    assert!(!calls(&output).contains(&Call::Play));
}

#[test]
fn open_waits_for_a_paste_batched_with_the_focus_click() -> TestResult {
    for (field, text, focused) in [
        ("Track 1 notation", "x", false),
        ("Track 1 notation", "x", true),
        (TEMPO, "137", false),
        (TEMPO, "137", true),
    ] {
        let (mut h, menu, _, host) = with_menu();
        h.run();
        if focused {
            h.get_by_label(field).click();
            h.run();
        }
        let at = h.get_by_label(field).rect().center();
        quick_click(&mut h, at);
        h.input_mut().events.push(egui::Event::Paste(text.into()));
        menu.send(MenuAction::Open)?;
        steps(&mut h, 8);
        assert_eq!(
            h.state().pending_action(),
            Some(Then::Open),
            "{field} focused={focused}"
        );
        assert_eq!(host.borrow().asked, []);
    }
    Ok(())
}
