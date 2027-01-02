//! Editing, export, session resume and recovery. The tests operate the window
//! and use a fake machine to check what reached the sound output.

use std::error::Error;
use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy::notice::Level;
use syzygy_audio::{EqSettings, StripSettings};
use syzygy_document::model::Model;
use syzygy_engine::Tempo;
use syzygy_export::{export_span, midi_bytes};

use super::closing::{Answer, Offer};
use super::test_support::{is_off, quiet, quiet_with_host, quit, with_quieter_ride, with_sound};
use super::ui_tests::{row, window};
use super::{DrumApp, MenuAction, Phase};
use crate::fake::{self, Call, FakeHost, SharedHost, SharedOutput};
use crate::menu::Export;
use syzygy_document::fixtures::{four_tracks, row as model_row, row_mut};
use syzygy_document::volume::Volume;

type TestResult = Result<(), Box<dyn Error>>;

/// A window that listens to a menu, which the test sends choices through.
fn with_menu(app: DrumApp) -> (Harness<'static, DrumApp>, Sender<MenuAction>) {
    let (sender, receiver) = channel();
    let mut harness = window(app.with_menu_events(receiver), 1000.0, egui::Theme::Dark);
    harness.run();
    (harness, sender)
}

fn notation(harness: &Harness<'static, DrumApp>) -> Result<String, &'static str> {
    row(harness, 0).map(|row| row.notation.clone())
}

/// Make one observable edit and keep both states for undo and redo.
fn edit_step(harness: &mut Harness<'static, DrumApp>) -> Result<(String, String), &'static str> {
    let before = notation(harness)?;
    harness.get_by_label("Track 1 step 2: rest").click();
    harness.run();
    let after = notation(harness)?;
    assert_ne!(before, after);
    Ok((before, after))
}

fn press(harness: &Harness<'static, DrumApp>, pressed: bool) {
    harness.event(egui::Event::PointerButton {
        pos: egui::pos2(5.0, 5.0),
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::default(),
    });
}

/// The strips the sound output was given since the calls were last cleared.
fn strips(output: &SharedOutput) -> Vec<(usize, StripSettings)> {
    output
        .borrow()
        .calls
        .iter()
        .filter_map(|call| match call {
            Call::TrackStrip(track, settings) => Some((*track, *settings)),
            _ => None,
        })
        .collect()
}

fn silence() -> StripSettings {
    StripSettings::new(0.0, EqSettings::FLAT)
}

// ---------------------------------------------------------------------------
// Undo and redo

#[test]
fn the_undo_and_redo_buttons_follow_what_there_is_to_undo_and_redo() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    assert!(is_off(&harness, "Undo"));
    assert!(is_off(&harness, "Redo"));

    let (before, after) = edit_step(&mut harness)?;
    assert!(harness.state().is_edited());
    assert!(!is_off(&harness, "Undo"));
    assert!(is_off(&harness, "Redo"));

    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(notation(&harness)?, before);
    // Back at the saved pattern, so nothing is edited.
    assert!(!harness.state().is_edited());
    assert!(is_off(&harness, "Undo"));
    assert!(!is_off(&harness, "Redo"));

    harness.get_by_label("Redo").click();
    harness.run();
    assert_eq!(notation(&harness)?, after);
    assert!(harness.state().is_edited());
    Ok(())
}

#[test]
fn the_edit_menu_undoes_and_redoes_and_does_nothing_when_there_is_nothing() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    menu.send(MenuAction::Undo)?;
    menu.send(MenuAction::Redo)?;
    harness.run();
    assert!(!harness.state().is_edited());

    let (before, after) = edit_step(&mut harness)?;
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?, before);
    menu.send(MenuAction::Redo)?;
    harness.run();
    assert_eq!(notation(&harness)?, after);
    // Nothing left to redo.
    menu.send(MenuAction::Redo)?;
    harness.run();
    assert_eq!(notation(&harness)?, after);
    Ok(())
}

#[test]
fn the_keyboard_undoes_and_redoes_when_no_text_field_has_it() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    let (before, after) = edit_step(&mut harness)?;
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(notation(&harness)?, before);
    harness.key_press_modifiers(
        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        egui::Key::Z,
    );
    harness.run();
    assert_eq!(notation(&harness)?, after);
    Ok(())
}

#[test]
fn shortcuts_in_one_frame_keep_their_order() -> TestResult {
    let (mut harness, _) = with_menu(quiet());
    let (before, after) = edit_step(&mut harness)?;
    let undo = egui::Modifiers::COMMAND;
    let redo = undo | egui::Modifiers::SHIFT;
    // At the end of the history a leading Redo has no effect.
    for (keys, expected) in [([undo, redo], after), ([redo, undo], before)] {
        harness
            .input_mut()
            .events
            .extend(keys.into_iter().flat_map(super::test_support::history_keys));
        harness.run();
        assert_eq!(notation(&harness)?, expected);
    }
    Ok(())
}

#[test]
fn a_drag_is_one_step() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    harness.event(egui::Event::PointerMoved(egui::pos2(5.0, 5.0)));
    press(&harness, true);
    // The press reaches the window in this frame, before anything changes.
    harness.step();
    for volume in [90, 70, 40] {
        harness.state_mut().model.master.volume = Volume::clamped(volume);
        harness.step();
    }
    press(&harness, false);
    harness.step();
    harness.run();
    assert_eq!(harness.state().model.master.volume.percent(), 40);
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(harness.state().model.master.volume.percent(), 100);
    assert!(!harness.state().history.can_undo());
    Ok(())
}

#[test]
fn only_the_last_hundred_steps_are_kept() {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    for volume in 0..120 {
        harness.state_mut().model.master.volume = Volume::clamped(volume);
        harness.run();
    }
    assert!(harness.state().history.can_undo());
    let mut kept = 0;
    while harness.state().history.can_undo() {
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        kept += 1;
        assert!(kept <= 100, "more than a hundred steps");
    }
    assert_eq!(kept, 100);
}

#[test]
fn typing_is_one_step_until_the_field_is_left_or_a_pause() -> TestResult {
    let (app, host) = quiet_with_host();
    let (mut harness, menu) = with_menu(app);
    let before = notation(&harness)?;
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    let type_one = |harness: &mut Harness<'static, DrumApp>| {
        harness.get_by_label("Track 1 notation").type_text(".");
        harness.step();
    };
    type_one(&mut harness);
    type_one(&mut harness);
    // A pause of more than a second starts another step, though the field still has the keyboard.
    fake::advance(&host, Duration::from_secs(2));
    type_one(&mut harness);
    type_one(&mut harness);
    harness.key_press(egui::Key::Enter);
    harness.run();
    let typed = notation(&harness)?;
    assert_eq!(typed.len(), before.len() + 4);

    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?.len(), before.len() + 2);
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?, before);
    assert!(!harness.state().history.can_undo());
    Ok(())
}

#[test]
fn typing_in_the_next_field_at_once_is_a_step_of_its_own() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    let second =
        |harness: &Harness<'static, DrumApp>| row(harness, 1).map(|row| row.notation.clone());
    let untouched = second(&harness)?;
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text(".");
    harness.run();
    let first = notation(&harness)?;
    // The keyboard goes straight on to the next field, as with Tab.
    harness.get_by_label("Track 2 notation").focus();
    harness.run();
    harness.get_by_label("Track 2 notation").type_text(".");
    harness.run();
    assert_ne!(second(&harness)?, untouched);
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(second(&harness)?, untouched);
    assert_eq!(notation(&harness)?, first);
    Ok(())
}

#[test]
fn menu_undo_in_the_same_frame_as_typing_goes_to_the_field() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    let before = notation(&harness)?;
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.event(egui::Event::Text("xx".into()));
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?, before);
    assert!(harness.ctx.text_edit_focused());
    assert!(!harness.state().history.can_undo());

    menu.send(MenuAction::Redo)?;
    harness.run();
    assert_eq!(notation(&harness)?.len(), before.len() + 2);
    assert!(!harness.state().history.can_redo());
    Ok(())
}

#[test]
fn undo_from_the_menu_goes_to_the_text_field_that_has_the_keyboard() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    let before = notation(&harness)?;
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text("xx");
    harness.run();
    let typed = notation(&harness)?;
    assert_eq!(typed.len(), before.len() + 2);

    // The field undoes its own typing; the pattern's history is left alone.
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?, before);
    assert!(!harness.state().history.can_undo());
    assert!(!harness.state().is_edited());

    // Redo is the field's too.
    menu.send(MenuAction::Redo)?;
    harness.run();
    assert_eq!(notation(&harness)?, typed);
    assert!(!harness.state().history.can_redo());
    Ok(())
}

#[test]
fn other_menu_choices_still_work_while_a_text_field_has_the_keyboard() -> TestResult {
    let (app, output, _host) = with_sound();
    let (mut harness, menu) = with_menu(app);
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    menu.send(MenuAction::TogglePlay)?;
    harness.run();
    assert_eq!(output.borrow().calls, vec![Call::Play]);
    Ok(())
}

#[test]
fn undo_waits_while_the_question_about_unsaved_changes_is_open() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    let (_, after) = edit_step(&mut harness)?;
    harness.get_by_label("Open…").click();
    harness.run();
    harness.get_by_label("Unsaved changes");
    menu.send(MenuAction::Undo)?;
    harness.run();
    assert_eq!(notation(&harness)?, after);
    Ok(())
}

#[test]
fn saving_keeps_the_history_and_opening_a_file_clears_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("kept.json");
    let (app, host) = quiet_with_host();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 1 step 2: rest").click();
    harness.run();

    host.borrow_mut().answers.push_back(path.clone());
    harness.get_by_label("Save as…").click();
    harness.run();
    assert!(!harness.state().is_edited());
    assert!(!is_off(&harness, "Undo"));
    // Undoing past the save is an edit again.
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(harness.state().is_edited());

    host.borrow_mut().answers.push_back(path);
    harness.get_by_label("Open…").click();
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.run();
    harness.get_by_label("Opened kept.json");
    assert!(is_off(&harness, "Undo"));
    assert!(is_off(&harness, "Redo"));
    Ok(())
}

#[test]
fn the_audio_gets_the_restored_pattern_tempo_and_rows_with_their_names() -> TestResult {
    let (app, output, _host) = with_sound();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    let first = output
        .borrow()
        .calls
        .iter()
        .find_map(|call| call.arrangement().cloned())
        .ok_or("no arrangement was sent")?;
    let names: Vec<_> = (0..4).map(|track| first.track_id(track)).collect();

    // Removing a row and undoing it sends the rows again under the same names.
    harness.get_by_label("Remove track 1").click();
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Undo").click();
    harness.run();
    let restored = output
        .borrow()
        .calls
        .iter()
        .find_map(|call| call.arrangement().cloned())
        .ok_or("no arrangement was sent")?;
    assert_eq!(restored.pattern(), first.pattern());
    let restored_names: Vec<_> = (0..4).map(|track| restored.track_id(track)).collect();
    assert_eq!(restored_names, names);

    // A tempo change is restored through the tempo path, without a new arrangement.
    harness
        .get_by_label("Tempo in beats per minute")
        .set_value_accesskit(133.0);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(output.borrow().calls, vec![Call::Tempo(100)]);
    Ok(())
}

#[test]
fn a_removed_row_comes_back_with_its_open_equalizer() {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 2 equalizer").click();
    harness.run();
    harness.get_by_label("Track 2 equalizer low");
    harness.get_by_label("Remove track 1").click();
    harness.run();
    // The second row is now the first and keeps its open panel.
    harness.get_by_label("Track 1 equalizer low");
    harness.get_by_label("Undo").click();
    harness.run();
    harness.get_by_label("Track 2 equalizer low");
    assert!(harness.query_by_label("Track 1 equalizer low").is_none());
}

// ---------------------------------------------------------------------------
// Mute and solo

#[test]
fn every_track_has_a_mute_and_a_solo_button_that_toggle_the_row() -> TestResult {
    let mut harness = window(quiet(), 1000.0, egui::Theme::Light);
    harness.run();
    for track in 1..=4 {
        harness.get_by_label(&format!("Track {track} mute"));
        harness.get_by_label(&format!("Track {track} solo"));
    }
    harness.get_by_label("Track 2 mute").click();
    harness.get_by_label("Track 3 solo").click();
    harness.run();
    assert!(row(&harness, 1)?.muted && !row(&harness, 1)?.solo);
    assert!(row(&harness, 2)?.solo && !row(&harness, 2)?.muted);
    // The volume is not touched.
    assert_eq!(row(&harness, 1)?.strip.volume.percent(), 100);
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    assert!(!row(&harness, 1)?.muted);
    Ok(())
}

#[test]
fn muting_ramps_only_that_track_to_silence_and_unmuting_brings_it_back() {
    let (app, output, _host) = with_sound();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    // Only the strip is sent: no new arrangement, so playback does not restart or click.
    assert_eq!(output.borrow().calls, vec![Call::TrackStrip(1, silence())]);
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    assert_eq!(
        output.borrow().calls,
        vec![Call::TrackStrip(1, StripSettings::NEUTRAL)]
    );
}

#[test]
fn a_solo_silences_the_other_tracks_and_keeps_the_volume_of_the_soloed_one() -> TestResult {
    let (app, output, _host) = with_quieter_ride()?;
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness
        .get_by_label("Track 3 volume")
        .set_value_accesskit(50.0);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 3 solo").click();
    harness.run();
    assert_eq!(
        strips(&output),
        vec![(0, silence()), (1, silence()), (3, silence())]
    );
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 3 solo").click();
    harness.run();
    assert_eq!(
        strips(&output),
        vec![
            // The ride is at volume 80, and the gain is the square of that.
            (0, StripSettings::new(0.8 * 0.8, EqSettings::FLAT)),
            (1, StripSettings::NEUTRAL),
            (3, StripSettings::NEUTRAL)
        ]
    );
    assert_eq!(row(&harness, 2)?.strip.volume.percent(), 50);
    Ok(())
}

#[test]
fn a_new_arrangement_carries_the_silenced_tracks() -> TestResult {
    let (app, output, _host) = with_quieter_ride()?;
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 1 step 2: rest").click();
    harness.run();
    let arrangement = output
        .borrow()
        .calls
        .iter()
        .find_map(|call| call.arrangement().cloned())
        .ok_or("no arrangement was sent")?;
    assert!(arrangement.strip(1).gain() < f32::EPSILON);
    // The ride keeps its own volume of 80, and the gain is the square of that.
    assert!((arrangement.strip(0).gain() - 0.8 * 0.8).abs() < f32::EPSILON);
    Ok(())
}

#[test]
fn undo_brings_a_muted_track_back_to_the_audio() -> TestResult {
    let (app, output, _host) = with_sound();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 2 mute").click();
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(!row(&harness, 1)?.muted);
    assert!(!harness.state().is_edited());
    assert_eq!(
        output.borrow().calls,
        vec![Call::TrackStrip(1, StripSettings::NEUTRAL)]
    );
    Ok(())
}

#[test]
fn the_tools_of_a_row_fit_the_narrowest_window() {
    for theme in crate::theme::THEMES {
        let mut harness = window(quiet(), 820.0, theme);
        harness.run();
        for track in 1..=4 {
            for label in [
                format!("Track {track} mute"),
                format!("Track {track} solo"),
                format!("Remove track {track}"),
            ] {
                let rect = harness.get_by_label(&label).rect();
                assert!(rect.right() <= 820.0 - 16.0, "{label} sticks out: {rect:?}");
                assert!(rect.width() >= 28.0 - 0.5);
            }
        }
    }
}

#[test]
fn a_muted_track_is_left_out_of_the_midi_file_and_silent_in_the_wav_file() -> TestResult {
    const KICK: usize = 3;
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    let export =
        |app: &mut DrumApp, action: MenuAction, name: &str| -> Result<Vec<u8>, Box<dyn Error>> {
            let path = directory.path().join(name);
            host.borrow_mut().answers.push_back(path.clone());
            app.perform(action, &ctx, std::time::Instant::now());
            fake::run_jobs(&host);
            app.collect_export();
            Ok(std::fs::read(path)?)
        };
    let all_midi = export(&mut app, MenuAction::Export(Export::Midi), "all.mid")?;
    let all_wav = export(&mut app, MenuAction::Export(Export::Wav), "all.wav")?;

    // Without the three-step kick the other tracks repeat after 5 beats instead of 15.
    let span = export_span(&app.model.pattern());
    row_mut(&mut app.model, KICK)?.muted = true;
    assert_ne!(export_span(&app.model.audible_pattern()), span);
    // The whole pattern still sets the length, so the files are as long as before.
    let muted_midi = export(&mut app, MenuAction::Export(Export::Midi), "muted.mid")?;
    assert_eq!(
        muted_midi,
        midi_bytes(&app.model.audible_pattern(), app.model.bpm, span)?
    );
    assert_ne!(muted_midi, all_midi);
    let muted_wav = export(&mut app, MenuAction::Export(Export::Wav), "muted.wav")?;
    assert_ne!(muted_wav, all_wav);
    assert_eq!(muted_wav.len(), all_wav.len());
    // Muting is the same as turning the volume to nothing.
    let kick = row_mut(&mut app.model, KICK)?;
    kick.muted = false;
    kick.strip.volume = Volume::clamped(0);
    assert_eq!(
        export(&mut app, MenuAction::Export(Export::Wav), "quiet.wav")?,
        muted_wav
    );

    // With a solo, only the soloed track has notes.
    row_mut(&mut app.model, KICK)?.strip.volume = Volume::clamped(100);
    row_mut(&mut app.model, 0)?.solo = true;
    let solo_midi = export(&mut app, MenuAction::Export(Export::Midi), "solo.mid")?;
    assert_eq!(app.model.audible_pattern().tracks.len(), 1);
    assert_eq!(
        solo_midi,
        midi_bytes(&app.model.audible_pattern(), app.model.bpm, span)?
    );
    Ok(())
}

#[test]
fn a_midi_export_of_a_pattern_where_nothing_is_heard_says_so() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("none.mid");
    let (mut app, host) = quiet_with_host();
    for row in &mut app.model.rows {
        row.muted = true;
    }
    host.borrow_mut().answers.push_back(path.clone());
    app.perform(
        MenuAction::Export(Export::Midi),
        &egui::Context::default(),
        std::time::Instant::now(),
    );
    let status = app.shown().ok_or("no status")?;
    assert_eq!(status.level, Level::Error);
    assert!(
        status.text.contains("every track is muted"),
        "{}",
        status.text
    );
    assert!(!path.exists());
    assert_eq!(host.borrow().jobs.len(), 0);
    Ok(())
}

// ---------------------------------------------------------------------------
// Export files are written whole or not at all

#[test]
fn a_finished_export_leaves_no_temporary_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    for (action, name) in [
        (MenuAction::Export(Export::Midi), "groove.mid"),
        (MenuAction::Export(Export::Wav), "groove.wav"),
    ] {
        host.borrow_mut()
            .answers
            .push_back(directory.path().join(name));
        app.perform(action, &ctx, std::time::Instant::now());
        fake::run_jobs(&host);
        app.collect_export();
    }
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory.path())? {
        names.push(entry?.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    assert_eq!(names, ["groove.mid", "groove.wav"]);
    Ok(())
}

#[test]
fn a_failed_export_leaves_neither_the_file_nor_a_temporary_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    // A folder that is not there: the temporary file cannot even be made.
    let missing = directory.path().join("no").join("groove.wav");
    host.borrow_mut().answers.push_back(missing);
    app.perform(
        MenuAction::Export(Export::Wav),
        &ctx,
        std::time::Instant::now(),
    );
    fake::run_jobs(&host);
    app.collect_export();
    assert_eq!(app.shown().map(|status| status.level), Some(Level::Error));
    // A folder where the file should go: the move fails after the whole file was written.
    let folder = directory.path().join("groove.mid");
    std::fs::create_dir(&folder)?;
    host.borrow_mut().answers.push_back(folder.clone());
    app.perform(
        MenuAction::Export(Export::Midi),
        &ctx,
        std::time::Instant::now(),
    );
    fake::run_jobs(&host);
    app.collect_export();
    assert_eq!(app.shown().map(|status| status.level), Some(Level::Error));
    assert!(folder.is_dir());
    let mut names = Vec::new();
    for entry in std::fs::read_dir(directory.path())? {
        names.push(entry?.file_name());
    }
    assert_eq!(names, [std::ffi::OsString::from("groove.mid")]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Session resume and system recovery

/// An app that keeps its own files, the recovery copy at `path` among them.
fn with_recovery(path: &Path) -> (DrumApp, SharedHost) {
    let host = fake::host([]);
    host.borrow_mut().data_folder = path.parent().map(Path::to_owned);
    let mut app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
    app.audio.dismiss_error();
    (app, host)
}

// ---------------------------------------------------------------------------
// A normal quit resumes automatically, without undo history or a recovery offer.

#[test]
fn session_save_reopens_the_file_and_another_save_updates_it() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("Syzygy/recovery.json");
    let file = directory.path().join("practice.json");
    let ctx = egui::Context::default();
    let (mut first, host) = with_recovery(&recovery);
    assert_eq!(first.model, Model::default());
    assert!(!first.is_edited());
    first.model = four_tracks();
    first.model.bpm = Tempo::clamped(73);
    first.model.set_notation(1, "Xxx");
    row_mut(&mut first.model, 1)?.step = syzygy_document::model::StepChoice::Tuplet {
        strokes: 3,
        beats: 4,
    };
    let snare = row_mut(&mut first.model, 2)?;
    snare.own_bpm = Some(Tempo::clamped(95));
    snare.muted = true;
    row_mut(&mut first.model, 0)?.sound =
        syzygy_document::model::SoundChoice::file(directory.path().join("kit/kick.wav"));
    first.model.master.set_eq(1, -3, 5);
    first.model.move_row(0, 3);
    first.ask_first(super::Then::Quit, &ctx);
    host.borrow_mut().answers.push_back(file.clone());
    first.answer(Answer::Save, &ctx);
    assert_eq!(first.window.phase, Phase::Closing);
    quit(&mut first);

    let (mut next, host) = with_recovery(&recovery);
    assert_eq!(next.model, first.model);
    assert_eq!(host.borrow().open_attempts, [73]);
    assert!(next.overview.state().overview().is_none());
    assert!(next.recovered.is_none());
    assert_eq!(next.window_title(), "practice.json — Syzygy");
    assert!(!next.history.can_undo() && !next.history.can_redo());
    next.model.bpm = Tempo::clamped(81);
    assert!(next.save(&ctx));
    assert_eq!(host.borrow().asked, []);
    assert_eq!(syzygy_document::storage::load(&file)?, next.model);
    // A clean window can close without going through the Quit dialog.
    quit(&mut next);
    let (again, _) = with_recovery(&recovery);
    assert_eq!(again.model, next.model);
    assert_eq!(again.save_point.path(), Some(file.as_path()));
    Ok(())
}

#[test]
fn session_discard_reopens_the_draft_and_never_targets_the_old_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let original = directory.path().join("original.json");
    let other = directory.path().join("new.json");
    let ctx = egui::Context::default();
    let (mut saved, _) = with_recovery(&recovery);
    saved.model = four_tracks();
    assert!(saved.save_to(&original));
    quit(&mut saved);
    let bytes = std::fs::read(&original)?;
    let (mut first, _) = with_recovery(&recovery);
    assert_eq!(first.save_point.path(), Some(original.as_path()));
    first.model.bpm = Tempo::clamped(61);
    first.model.set_notation(0, "Xx.g");
    first.model.set_notation(0, "Xx.?");
    first.model.set_notation(2, "");
    first.model.move_row(0, 1);
    first.ask_first(super::Then::Quit, &ctx);
    first.answer(Answer::Discard, &ctx);
    quit(&mut first);
    assert!(!recovery.exists());

    let (mut next, host) = with_recovery(&recovery);
    assert_eq!(next.model, first.model);
    assert_eq!(next.model.invalid_notation_rows(), [1, 2]);
    assert_eq!(model_row(&next.model, 1)?.cell.to_string(), "Xx.g");
    assert_eq!(next.window_title(), "Untitled (edited) — Syzygy");
    assert!(next.recovered.is_none());
    assert!(!next.history.can_undo() && !next.history.can_redo());
    assert!(!next.save(&ctx));
    assert_eq!(host.borrow().asked, [crate::host::FileRequest::SavePattern]);
    next.model.set_notation(1, "Xxxg");
    next.model.set_notation(2, "X..");
    next.ask_first(super::Then::Quit, &ctx);
    host.borrow_mut().answers.push_back(other.clone());
    next.answer(Answer::Save, &ctx);
    quit(&mut next);
    let (again, _) = with_recovery(&recovery);
    assert_eq!(again.model, next.model);
    assert_eq!(again.save_point.path(), Some(other.as_path()));
    assert_eq!(std::fs::read(&original)?, bytes);
    Ok(())
}

#[test]
fn session_quit_shows_what_discard_keeps_and_cancel_leaves_the_window_open() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let (mut app, _) = with_recovery(&recovery);
    app.model.set_notation(0, "X...");
    let (mut harness, menu) = with_menu(app);
    harness.get_by_label("Track 1 step 4: rest").click();
    harness.run();
    harness.state_mut().model.set_notation(0, "Xxx?");
    let expected = harness.state().model.clone();
    let error = model_row(&expected, 0)?
        .notation_error
        .as_deref()
        .ok_or("valid")?;
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label("If you discard, Syzygy will try to reopen this draft as Untitled.");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert!(!directory.path().join("last-session.json").exists());
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Closing);
    quit(harness.state_mut());

    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    host.borrow_mut().data_folder = recovery.parent().map(Path::to_owned);
    let app = DrumApp::new(Box::new(FakeHost(host)));
    let mut next = window(app, 1000.0, egui::Theme::Dark);
    next.run();
    next.get_by_label(error);
    assert_eq!(next.state().model, expected);
    assert!(is_off(&next, "Undo"));
    assert!(is_off(&next, "Redo"));
    assert!(!output.borrow().calls.contains(&Call::Play));
    next.get_by_label("Track 1 step 2: rest").click();
    next.run();
    assert!(!is_off(&next, "Undo"));
    next.get_by_label("Undo").click();
    next.run();
    assert_eq!(next.state().model, expected);
    Ok(())
}

#[test]
fn session_invalid_save_then_discard_keeps_the_two_versions_separate() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let file = directory.path().join("groove.json");
    let ctx = egui::Context::default();
    let (mut first, host) = with_recovery(&recovery);
    first.model.set_notation(0, "Xxx");
    first.model.set_notation(0, "Xx?");
    first.ask_first(super::Then::Quit, &ctx);
    host.borrow_mut().answers.push_back(file.clone());
    first.answer(Answer::Save, &ctx);
    assert_eq!(first.window.phase, Phase::Editing);
    assert!(first.is_edited());
    assert_eq!(
        model_row(&syzygy_document::storage::load(&file)?, 0)?.notation,
        "Xxx"
    );
    first.ask_first(super::Then::Quit, &ctx);
    first.answer(Answer::Discard, &ctx);
    quit(&mut first);

    let (next, _) = with_recovery(&recovery);
    assert_eq!(next.model, first.model);
    assert_eq!(next.save_point.path(), None);
    assert_eq!(
        syzygy_document::storage::load(&file)?,
        first.model.playable().into_owned()
    );
    Ok(())
}

#[test]
fn session_reopens_the_latest_saved_file_under_its_name() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let file = directory.path().join("groove.json");
    let (mut first, _) = with_recovery(&recovery);
    first.model.bpm = Tempo::clamped(70);
    assert!(first.save_to(&file));
    quit(&mut first);

    let mut changed = four_tracks();
    changed.bpm = Tempo::clamped(141);
    changed.set_own_bpm(1, Some(Tempo::clamped(95)));
    syzygy_document::storage::save(&file, &changed)?;
    let (mut next, host) = with_recovery(&recovery);
    assert_eq!(next.model, changed);
    assert_eq!(next.save_point.path(), Some(file.as_path()));
    assert!(!next.is_edited());
    assert_eq!(host.borrow().open_attempts, [141]);
    assert!(next.overview.state().overview().is_none());
    next.model.bpm = Tempo::clamped(73);
    assert!(next.save(&egui::Context::default()));
    assert_eq!(host.borrow().asked, []);
    assert_eq!(syzygy_document::storage::load(&file)?, next.model);
    Ok(())
}

#[test]
fn session_never_saves_over_an_unreadable_or_missing_pattern() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let file = directory.path().join("groove.json");
    let (mut first, _) = with_recovery(&recovery);
    first.model.bpm = Tempo::clamped(72);
    assert!(first.save_to(&file));
    quit(&mut first);
    std::fs::write(&file, "broken")?;
    for missing in [false, true] {
        if missing {
            std::fs::remove_file(&file)?;
        }
        let (mut next, _) = with_recovery(&recovery);
        assert_eq!(next.model, first.model);
        assert_eq!(next.save_point.path(), None);
        assert!(next.is_edited());
        assert!(!next.save(&egui::Context::default()));
        assert_eq!(file.exists(), !missing);
        if !missing {
            assert_eq!(std::fs::read_to_string(&file)?, "broken");
        }
    }
    Ok(())
}

#[test]
fn quitting_with_the_session_path_as_the_current_file_keeps_the_pattern() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let session = directory.path().join("last-session.json");
    let (mut app, _) = with_recovery(&directory.path().join("recovery.json"));
    app.model.bpm = Tempo::clamped(67);
    // A previous release allowed the session name. Preserve such files.
    syzygy_document::storage::save(&session, &app.model)?;
    app.open_from(&session);
    assert!(!app.save(&egui::Context::default()));
    app.on_exit();
    assert_eq!(syzygy_document::storage::load(&session)?, app.model);
    Ok(())
}

#[test]
fn session_destination_keeps_a_pattern_after_opening_another_file() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let session = directory.path().join("last-session.json");
    let other = directory.path().join("another.json");
    let (mut app, _) = with_recovery(&recovery);
    app.model.bpm = Tempo::clamped(69);
    let original = app.model.clone();
    syzygy_document::storage::save(&session, &original)?;
    app.open_from(&session);
    let bytes = std::fs::read(&session)?;

    syzygy_document::storage::save(&other, &Model::default())?;
    app.open_from(&other);
    assert_eq!(app.save_point.path(), Some(other.as_path()));
    app.ask_first(super::Then::Quit, &egui::Context::default());
    app.on_exit();

    assert_eq!(std::fs::read(&session)?, bytes);
    assert_eq!(syzygy_document::storage::load(&session)?, original);
    Ok(())
}

#[cfg(unix)]
#[test]
fn session_destination_keeps_a_pattern_opened_through_a_link_on_discard() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let session = directory.path().join("last-session.json");
    let alias = directory.path().join("practice.json");
    let original = Model::default();
    syzygy_document::storage::save(&session, &original)?;
    let bytes = std::fs::read(&session)?;
    std::os::unix::fs::symlink(&session, &alias)?;

    let (mut app, _) = with_recovery(&recovery);
    app.open_from(&alias);
    assert_eq!(app.save_point.path(), Some(alias.as_path()));
    app.model.bpm = Tempo::clamped(70);
    let ctx = egui::Context::default();
    app.ask_first(super::Then::Quit, &ctx);
    app.answer(Answer::Discard, &ctx);
    assert_eq!(app.window.phase, Phase::Closing);
    app.on_exit();

    assert_eq!(std::fs::read(&alias)?, bytes);
    assert_eq!(syzygy_document::storage::load(&alias)?, original);
    Ok(())
}

#[test]
fn a_writable_folder_does_not_make_a_blocked_recovery_file_usable() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let (mut app, _) = with_recovery(&recovery);
    std::fs::create_dir(directory.path().join("last-session.json"))?;
    std::fs::create_dir(&recovery)?;
    app.model.set_notation(0, "Xxx");
    let (mut harness, menu) = with_menu(app);
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label("Session storage is unavailable. Discarding will lose these changes.");
    harness.get_by_label("Cancel").click();
    harness.run();
    std::fs::remove_dir(&recovery)?;
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label_contains("can keep a recovery copy of these changes");
    Ok(())
}

#[test]
fn blocked_session_with_only_playable_edits_offers_recovery_without_a_loss_warning() -> TestResult {
    let directory = tempfile::tempdir()?;
    std::fs::create_dir(directory.path().join("last-session.json"))?;
    let (mut app, _) = with_recovery(&directory.path().join("recovery.json"));
    app.model.set_notation(0, "Xxx");
    let (mut harness, menu) = with_menu(app);
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label(
        "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of these changes.",
    );
    assert!(harness.query_by_label_contains("will be lost").is_none());
    Ok(())
}

#[test]
fn blocked_session_warns_that_recovery_keeps_only_playable_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let session = directory.path().join("last-session.json");
    std::fs::create_dir(&session)?;
    let (mut app, _) = with_recovery(&recovery);
    app.model.bpm = Tempo::clamped(67);
    app.model.set_notation(0, "Xxx");
    let playable = app.model.clone();
    app.model.set_notation(0, "Xxx?");
    discard_with_blocked_session(
        app,
        "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of the playable changes. Unfinished notation will be lost.",
    )?;
    assert!(session.is_dir());
    let (next, _) = with_recovery(&recovery);
    assert_eq!(next.model, Model::default());
    assert_eq!(next.recovered, Some(playable));
    Ok(())
}

fn make_read_only(path: &Path) -> std::io::Result<()> {
    let mut permissions = std::fs::metadata(path)?.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions)
}

fn discard_with_blocked_session(app: DrumApp, hint: &str) -> TestResult {
    let (mut harness, menu) = with_menu(app);
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label(hint);
    assert!(
        harness
            .query_by_label_contains("will try to reopen")
            .is_none()
    );
    harness.get_by_label("Discard changes").click();
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Closing);
    quit(harness.state_mut());
    Ok(())
}

#[test]
fn an_empty_read_only_recovery_file_cannot_keep_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let (mut app, _) = with_recovery(&recovery);
    std::fs::create_dir(directory.path().join("last-session.json"))?;
    app.model.set_notation(0, "Xxx");
    std::fs::write(&recovery, "")?;
    make_read_only(&recovery)?;
    discard_with_blocked_session(
        app,
        "Session storage is unavailable. Discarding will lose these changes.",
    )?;
    assert!(with_recovery(&recovery).0.recovered.is_none());
    Ok(())
}

#[test]
fn read_only_recovery_can_offer_only_the_edits_already_on_disk() -> TestResult {
    for (tempo, hint) in [
        (
            67,
            "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of these changes.",
        ),
        (
            68,
            "Session storage is unavailable. Discarding will lose these changes.",
        ),
    ] {
        let directory = tempfile::tempdir()?;
        let recovery = directory.path().join("recovery.json");
        let (mut app, _) = with_recovery(&recovery);
        std::fs::create_dir(directory.path().join("last-session.json"))?;
        app.model.bpm = Tempo::clamped(67);
        app.copy_now();
        let copied = app.model.clone();
        make_read_only(&recovery)?;
        app.model.bpm = Tempo::clamped(tempo);
        discard_with_blocked_session(app, hint)?;
        assert_eq!(with_recovery(&recovery).0.recovered, Some(copied));
    }
    Ok(())
}

#[test]
fn a_read_only_session_loses_unfinished_text_but_keeps_playable_edits_in_recovery() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let session = directory.path().join("last-session.json");
    syzygy_document::storage::session::write(&session, &Model::default(), None)?;
    let (mut app, _) = with_recovery(&recovery);
    make_read_only(&session)?;
    app.model.set_notation(0, "Xxx");
    let playable = app.model.clone();
    app.model.set_notation(0, "Xxx?");
    discard_with_blocked_session(
        app,
        "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of the playable changes. Unfinished notation will be lost.",
    )?;
    let (next, _) = with_recovery(&recovery);
    assert_eq!(next.model, Model::default());
    assert_eq!(next.recovered, Some(playable));
    Ok(())
}

#[test]
fn what_is_typed_behind_a_question_does_not_reach_the_field() -> TestResult {
    let (mut harness, menu) = with_menu(quiet());
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Track 1 notation").type_text("x");
    harness.run();
    let typed = notation(&harness)?;
    menu.send(MenuAction::Quit)?;
    // From the very next frame on.
    for _ in 0..4 {
        harness.step();
        harness
            .input_mut()
            .events
            .push(egui::Event::Text("x".to_owned()));
    }
    harness.run();
    harness.get_by_label("Unsaved changes");
    assert_eq!(notation(&harness)?, typed);
    Ok(())
}

#[test]
fn quitting_checks_again_after_a_blocked_session_is_moved_aside() -> TestResult {
    let directory = tempfile::tempdir()?;
    let session = directory.path().join("last-session.json");
    std::fs::write(&session, "broken")?;
    let (mut app, _) = with_recovery(&directory.path().join("recovery.json"));
    app.model.set_notation(0, "Xx?");
    let (mut harness, menu) = with_menu(app);

    menu.send(MenuAction::Open)?;
    harness.run();
    harness.get_by_label("Unsaved changes");
    assert!(harness.query_by_label_contains("Session storage").is_none());
    assert!(
        harness
            .query_by_label_contains("will try to reopen")
            .is_none()
    );
    harness.get_by_label("Cancel").click();
    harness.run();

    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label("Session storage is unavailable. Discarding will lose these changes.");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(std::fs::read_to_string(&session)?, "broken");
    std::fs::rename(&session, directory.path().join("kept.json"))?;
    menu.send(MenuAction::Quit)?;
    harness.run();
    harness.get_by_label("If you discard, Syzygy will try to reopen this draft as Untitled.");
    assert!(harness.query_by_label_contains("Session storage").is_none());
    Ok(())
}

#[test]
fn session_only_asks_again_on_quit_after_the_resumed_draft_changes() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let ctx = egui::Context::default();
    let (mut first, _) = with_recovery(&recovery);
    first.model.bpm = Tempo::clamped(61);
    first.model.set_notation(0, "Xx?");
    first.ask_first(super::Then::Quit, &ctx);
    first.answer(Answer::Discard, &ctx);
    quit(&mut first);

    for _ in 0..3 {
        let (mut next, _) = with_recovery(&recovery);
        assert_eq!(next.model, first.model);
        assert_eq!(next.window_title(), "Untitled (edited) — Syzygy");
        next.ask_first(super::Then::Quit, &ctx);
        assert!(next.window.question().is_none());
        assert_eq!(next.window.phase, Phase::Closing);
        quit(&mut next);
        assert!(!recovery.exists());
    }

    let (mut next, _) = with_recovery(&recovery);
    next.ask_first(super::Then::Open, &ctx);
    assert_eq!(next.pending_action(), Some(super::Then::Open));
    next.answer(Answer::Cancel, &ctx);
    next.model.set_notation(0, "Xx??");
    assert_eq!(
        next.model.playable().into_owned(),
        first.model.playable().into_owned()
    );
    next.ask_first(super::Then::Quit, &ctx);
    assert_eq!(next.pending_action(), Some(super::Then::Quit));
    next.answer(Answer::Cancel, &ctx);
    next.model.set_notation(0, "Xx?");
    next.ask_first(super::Then::Quit, &ctx);
    assert!(next.window.question().is_none());
    assert_eq!(next.window.phase, Phase::Closing);
    Ok(())
}

#[test]
fn session_unchanged_draft_needs_a_file_but_no_second_recovery_copy() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let ctx = egui::Context::default();
    let (mut first, _) = with_recovery(&recovery);
    let original = first.model.clone();
    first.model.set_notation(0, "Xx?");
    first.ask_first(super::Then::Quit, &ctx);
    first.answer(Answer::Discard, &ctx);
    quit(&mut first);

    // A system quit bypasses the question. A recovery copy here would
    // offer the very same pattern stripped of its unfinished text.
    let (mut next, _) = with_recovery(&recovery);
    quit(&mut next);
    assert!(!recovery.exists());
    let (mut again, _) = with_recovery(&recovery);
    assert_eq!(again.model, first.model);
    assert!(again.recovered.is_none());
    again
        .model
        .set_notation(0, &model_row(&original, 0)?.notation);
    assert_eq!(again.model, original);
    again.ask_first(super::Then::Quit, &ctx);
    assert_eq!(again.pending_action(), Some(super::Then::Quit));
    Ok(())
}

#[test]
fn session_after_system_quit_returns_to_the_last_file_if_recovery_is_declined() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let file = directory.path().join("a.json");
    let (mut first, _) = with_recovery(&recovery);
    first.model.bpm = Tempo::clamped(70);
    assert!(first.save_to(&directory.path().join("b.json")));
    first.on_exit();
    drop(first);

    let (mut interrupted, _) = with_recovery(&recovery);
    let saved = Model::default();
    syzygy_document::storage::save(&file, &saved)?;
    interrupted.open_from(&file);
    interrupted.model.bpm = Tempo::clamped(141);
    interrupted.on_exit();

    let lost = interrupted.model.clone();
    drop(interrupted);
    let (mut next, _) = with_recovery(&recovery);
    assert_eq!(next.recovered, Some(lost));
    next.settle_offer(Offer::Discard);
    assert_eq!(next.save_point.path(), Some(file.as_path()));
    assert_eq!(next.model, saved);
    assert!(!next.is_edited());
    assert_eq!(syzygy_document::storage::load(&file)?, saved);

    // Even if A disappears, the fallback must be its saved contents, not
    // the interrupted edits or an unrelated earlier session.
    std::fs::remove_file(&file)?;
    drop(next);
    let (fallback, _) = with_recovery(&recovery);
    assert_eq!(fallback.model, saved);
    assert!(fallback.is_edited());
    assert_eq!(fallback.save_point.path(), None);
    Ok(())
}

#[test]
fn session_warns_when_a_corrupt_or_newer_copy_blocks_resume() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let session = directory.path().join("last-session.json");
    let file = directory.path().join("groove.json");
    syzygy_document::storage::session::write(&session, &Model::default(), None)?;
    let mut newer: serde_json::Value = serde_json::from_slice(&std::fs::read(&session)?)?;
    *newer
        .get_mut("session_version")
        .ok_or("missing session version")? = 99.into();
    for bytes in [b"broken".to_vec(), serde_json::to_vec(&newer)?] {
        std::fs::write(&session, &bytes)?;
        for bpm in [61, 72] {
            let (mut app, _) = with_recovery(&recovery);
            assert_eq!(app.model, Model::default());
            let warning = app.shown().ok_or("no warning about the blocked session")?;
            assert!(warning.level == Level::Error && warning.text.contains("last-session.json"));
            app.model.bpm = Tempo::clamped(bpm);
            assert!(app.save_to(&file));
            quit(&mut app);
            assert_eq!(std::fs::read(&session)?, bytes);
            assert_eq!(syzygy_document::storage::load(&file)?, app.model);
        }
    }
    std::fs::remove_file(&session)?;
    let (mut app, _) = with_recovery(&recovery);
    assert!(app.shown().is_none());
    app.open_from(&file);
    quit(&mut app);
    assert_eq!(
        with_recovery(&recovery).0.save_point.path(),
        Some(file.as_path())
    );
    Ok(())
}

#[test]
fn session_and_a_pending_recovery_survive_quitting_at_the_offer() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let ctx = egui::Context::default();
    let (mut draft, _) = with_recovery(&recovery);
    draft.model.bpm = Tempo::clamped(60);
    draft.ask_first(super::Then::Quit, &ctx);
    draft.answer(Answer::Discard, &ctx);
    draft.on_exit();
    let discarded = draft.model.clone();
    drop(draft);

    let (mut interrupted, _) = with_recovery(&recovery);
    interrupted.model.bpm = Tempo::clamped(75);
    interrupted.on_exit();
    let lost = interrupted.model.clone();
    drop(interrupted);
    let (mut offered, _) = with_recovery(&recovery);
    assert_eq!(offered.recovered.as_ref(), Some(&lost));
    offered.ask_first(super::Then::Quit, &ctx);
    assert!(offered.window.question().is_none());
    offered.on_exit();

    drop(offered);
    let (mut next, _) = with_recovery(&recovery);
    assert_eq!(next.recovered, Some(lost));
    next.settle_offer(Offer::Discard);
    next.keep_copy(&ctx);
    assert!(!recovery.exists());
    assert_eq!(next.model, discarded);
    assert!(next.is_edited());
    Ok(())
}

// The recovery copy is separate from the last ordinary session.

#[test]
fn ending_the_app_with_unsaved_changes_keeps_a_copy() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("Syzygy").join("recovery.json");
    let (mut app, _host) = with_recovery(&path);
    app.on_exit();
    // Nothing was changed, so nothing is kept.
    assert!(!path.exists());
    app.model.cycle_step(0, 0);
    app.on_exit();
    assert_eq!(
        syzygy_document::recovery::read(&path),
        syzygy_document::recovery::Found::Pattern(app.model.clone())
    );
    Ok(())
}

#[test]
fn text_that_no_copy_can_hold_is_no_reason_for_a_copy() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let (mut app, _host) = with_recovery(&path);
    app.model.set_notation(0, "X.q");
    assert!(app.is_edited());
    app.on_exit();
    // The copy would hold the pattern as it started, and be offered for nothing.
    assert!(!path.exists());

    // A pattern that was brought back is in no file, so it is kept again.
    app.recovered = Some(Model::default());
    app.settle_offer(Offer::Restore);
    app.on_exit();
    assert!(path.exists());
    Ok(())
}

#[test]
fn a_window_closed_after_the_users_answer_keeps_no_copy() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let (mut app, _host) = with_recovery(&path);
    app.model.cycle_step(0, 0);
    app.window.phase = Phase::Closing;
    app.on_exit();
    assert!(!path.exists());
    // Without a place for it, nothing is written either.
    let (mut app, _host) = quiet_with_host();
    app.model.cycle_step(0, 0);
    app.on_exit();
    Ok(())
}

#[test]
fn the_next_launch_offers_the_copy_and_restoring_it_brings_the_pattern_back() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let mut lost = four_tracks();
    lost.set_notation(0, "Xx.x");
    syzygy_document::recovery::write(&path, &lost)?;

    let (app, _host) = with_recovery(&path);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Unsaved pattern");
    // The window is behind the question: Space does not play.
    harness.key_press(egui::Key::Space);
    harness.run();
    harness.get_by_label("Restore it").click();
    harness.run();
    assert!(harness.query_by_label("Unsaved pattern").is_none());
    assert_eq!(harness.state().model, lost);
    // It belongs to no file and counts as edited, so closing asks about it.
    assert!(harness.state().is_edited());
    assert_eq!(harness.state().window_title(), "Untitled (edited) — Syzygy");
    assert!(is_off(&harness, "Undo"));
    harness.get_by_label("Restored the pattern that was not saved");
    // The copy is the only one until the pattern is somewhere else.
    assert!(path.exists());
    let app = harness.state_mut();
    assert!(!app.save_to(&directory.path().join("no folder/groove.json")));
    assert!(path.exists());
    assert!(app.save_to(&directory.path().join("groove.json")));
    harness.run();
    assert!(!path.exists());
    Ok(())
}

#[test]
fn an_answer_about_a_copy_that_has_no_place_any_more_still_settles_it() {
    let (mut app, _host) = quiet_with_host();
    let before = app.model.clone();
    let mut lost = before.clone();
    lost.cycle_step(0, 0);
    app.recovered = Some(lost);
    app.settle_offer(Offer::Discard);
    assert_eq!(app.recovered, None);
    assert_eq!(app.model, before);
}

#[test]
fn discarding_the_copy_keeps_the_default_pattern_and_removes_the_file() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let mut lost = four_tracks();
    lost.set_notation(0, "Xx.x");
    syzygy_document::recovery::write(&path, &lost)?;
    let (app, _host) = with_recovery(&path);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Discard it").hover();
    harness.run();
    harness.get_by_label("Discard it").click();
    harness.run();
    assert_eq!(harness.state().model, Model::default());
    assert!(!harness.state().is_edited());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn a_copy_that_is_not_a_pattern_is_not_offered() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    std::fs::write(&path, "not a pattern")?;
    let (app, _host) = with_recovery(&path);
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    assert!(harness.query_by_label("Unsaved pattern").is_none());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn a_copy_from_a_newer_version_survives_the_copy_of_this_session() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let kept = directory.path().join("recovery-kept.json");
    let newer = r#"{"version":99,"tracks":[]}"#;
    std::fs::write(&path, newer)?;

    let (mut app, _host) = with_recovery(&path);
    assert_eq!(app.recovered, None);
    assert_eq!(std::fs::read_to_string(&kept)?, newer);
    let status = app.shown().map(|status| status.text.as_str());
    assert_eq!(
        status,
        Some("A recovery copy that this version cannot read was kept as recovery-kept.json")
    );

    app.model.cycle_step(0, 0);
    app.on_exit();
    assert_eq!(std::fs::read_to_string(&kept)?, newer);
    assert_eq!(
        syzygy_document::recovery::read(&path),
        syzygy_document::recovery::Found::Pattern(app.model.clone())
    );
    Ok(())
}

/// A recovery copy from a newer version.
const NEWER: &str = r#"{"version":99,"tracks":[]}"#;

/// Puts a [`NEWER`] copy at `path` that cannot be moved aside: no name is free for it.
fn block(path: &Path) -> TestResult {
    syzygy_document::recovery::take_all_names(path)?;
    std::fs::write(path, NEWER)?;
    Ok(())
}

#[test]
fn a_fallback_copy_can_wait_one_launch_while_the_original_is_moved_aside() -> TestResult {
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let kept = directory.path().join("recovery-kept.json");
    block(&recovery)?;
    std::fs::create_dir(directory.path().join("last-session.json"))?;
    let (mut app, _) = with_recovery(&recovery);
    std::fs::remove_file(&kept)?;
    app.model.set_notation(0, "Xxx");
    let edits = app.model.clone();
    discard_with_blocked_session(
        app,
        "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of these changes.",
    )?;
    assert!(with_recovery(&recovery).0.recovered.is_none());
    assert_eq!(std::fs::read_to_string(&kept)?, NEWER);
    assert_eq!(with_recovery(&recovery).0.recovered, Some(edits));
    Ok(())
}

#[test]
fn a_copy_that_cannot_be_moved_aside_is_never_overwritten() -> TestResult {
    use eframe::App as _;
    for offer in [Offer::Restore, Offer::Discard] {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        let own = directory.path().join("recovery-session.json");
        block(&path)?;

        let (mut app, _host) = with_recovery(&path);
        assert_eq!(app.recovered, None);
        assert_eq!(
            app.shown().map(|status| status.text.as_str()),
            Some(
                "A recovery copy that this version cannot read was left in place; \
                 this session keeps its own copy as recovery-session.json"
            )
        );
        assert_eq!(app.shown().map(|status| status.level), Some(Level::Error));
        app.model.cycle_step(0, 0);
        app.on_exit();
        assert_eq!(std::fs::read_to_string(&path)?, NEWER);
        let lost = app.model.clone();
        assert_eq!(
            syzygy_document::recovery::read(&own),
            syzygy_document::recovery::Found::Pattern(lost.clone())
        );

        drop(app);
        // The next start offers what that session kept, and settles it there.
        let (mut app, _host) = with_recovery(&path);
        assert_eq!(app.recovered, Some(lost));
        app.settle_offer(offer);
        app.keep_copy(&egui::Context::default());
        assert_eq!(own.exists(), offer == Offer::Restore);
        assert_eq!(std::fs::read_to_string(&path)?, NEWER);
        // A later copy of this session goes to its own file too.
        app.model.cycle_step(0, 0);
        app.on_exit();
        assert!(own.exists());
        assert_eq!(std::fs::read_to_string(&path)?, NEWER);
    }
    Ok(())
}

#[test]
fn with_both_copies_blocked_none_is_written() -> TestResult {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let own = directory.path().join("recovery-session.json");
    block(&path)?;
    std::fs::write(&own, NEWER)?;

    let (mut app, _host) = with_recovery(&path);
    assert_eq!(app.recovered, None);
    assert_eq!(
        app.shown().map(|status| status.text.as_str()),
        Some(
            "Recovery copies that this version cannot read were left in place; \
             this session keeps no copy"
        )
    );
    app.model.cycle_step(0, 0);
    app.on_exit();
    assert_eq!(std::fs::read_to_string(&path)?, NEWER);
    assert_eq!(std::fs::read_to_string(&own)?, NEWER);
    Ok(())
}

#[test]
fn a_tempo_of_the_restored_pattern_reaches_the_audio() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let lost = Model {
        bpm: Tempo::clamped(133),
        ..Model::default()
    };
    syzygy_document::recovery::write(&path, &lost)?;
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    host.borrow_mut().data_folder = path.parent().map(Path::to_owned);
    let mut harness = window(
        DrumApp::new(Box::new(FakeHost(Rc::clone(&host)))),
        1000.0,
        egui::Theme::Dark,
    );
    harness.run();
    harness.get_by_label("Restore it").hover();
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Restore it").click();
    harness.run();
    assert!(matches!(
        output.borrow().calls.as_slice(),
        [Call::OpenPattern(_, 133, master)] if *master == lost.master.to_settings()
    ));
    Ok(())
}

#[test]
fn a_restored_pattern_that_is_discarded_lives_on_in_the_session() -> TestResult {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("recovery.json");
    let mut lost = four_tracks();
    lost.set_notation(0, "Xx.x");
    syzygy_document::recovery::write(&path, &lost)?;
    let (mut app, _host) = with_recovery(&path);
    app.settle_offer(Offer::Restore);
    app.window.phase = Phase::Closing;
    quit(&mut app);
    assert!(!path.exists());
    let (app, _host) = with_recovery(&path);
    assert_eq!((app.recovered, app.model), (None, lost));
    Ok(())
}

#[test]
fn an_unchanged_resumed_draft_leaves_no_open_question_while_quitting_after_export() -> TestResult {
    use super::closing_tests::press_close;
    use super::test_support::{answer, harness_for, window_commands};
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let midi = directory.path().join("practice.mid");
    let ctx = egui::Context::default();
    let (mut first, _) = with_recovery(&recovery);
    first.model.bpm = Tempo::clamped(61);
    first.ask_first(super::Then::Quit, &ctx);
    first.answer(Answer::Discard, &ctx);
    quit(&mut first);

    let (next, host) = with_recovery(&recovery);
    assert_eq!(next.model, first.model);
    assert!(next.is_edited());
    let mut harness = harness_for(next);
    answer(&host, midi.clone());
    harness.get_by_label("Export MIDI…").click();
    harness.run();
    assert_eq!(host.borrow().jobs.len(), 1);
    host.borrow_mut().asked.clear();
    harness.get_by_label("Open…").click();
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(super::Then::Open));
    harness.get_by_label("Unsaved changes");

    press_close(&mut harness);
    harness.run();
    assert!(harness.query_by_label("Unsaved changes").is_none());
    assert_eq!(harness.state().pending_action(), None);
    assert_eq!(host.borrow().asked, []);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    fake::run_jobs(&host);
    harness.step();
    assert!(midi.exists());
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    quit(harness.state_mut());
    let (again, _) = with_recovery(&recovery);
    assert_eq!(again.model, first.model);
    assert!(again.recovered.is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_saved_name_that_now_points_to_recovery_never_reopens_as_a_saved_file() -> TestResult {
    use eframe::App as _;
    for offer in [Offer::Discard, Offer::Restore] {
        let directory = tempfile::tempdir()?;
        let recovery = directory.path().join("recovery.json");
        let file = directory.path().join("a.json");
        let (mut first, _) = with_recovery(&recovery);
        first.model.bpm = Tempo::clamped(70);
        assert!(first.save_to(&file));
        let saved = first.model.clone();
        first.model.bpm = Tempo::clamped(141);
        let lost = first.model.clone();
        first.on_exit();
        drop(first);

        std::fs::remove_file(&file)?;
        std::os::unix::fs::symlink(&recovery, &file)?;
        let (mut next, _) = with_recovery(&recovery);
        assert_eq!(next.recovered.as_ref(), Some(&lost));
        next.settle_offer(offer);
        next.keep_copy(&egui::Context::default());
        assert_eq!(
            next.model,
            if offer == Offer::Restore { lost } else { saved }
        );
        assert!(next.is_edited());
        assert_eq!(next.save_point.path(), None);
        assert!(file.is_symlink());
        assert_eq!(recovery.exists(), offer == Offer::Restore);
    }
    Ok(())
}
