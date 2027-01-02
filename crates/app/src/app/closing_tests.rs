//! Tests of the questions about unsaved work and of closing the window.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};

use super::DrumApp;
use super::closing::{Answer, Phase, Then};
use super::test_support::{
    answer, delayed_click, harness, harness_for, key_down, quiet, quiet_with_host, status_text,
    window_commands, with_menu, with_sound,
};
use crate::fake::{self, SharedHost};
use crate::host::FileRequest;
use crate::menu::{Export, MenuAction};
use syzygy::notice::Topic;
use syzygy_document::fixtures::{four_tracks, row};
use syzygy_document::model::Model;
use syzygy_document::save_point::SavePoint;
use syzygy_document::storage;

fn save_invalid_draft_before(then: Then, status: &str) -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("practice.json");
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    let playable = app.model.clone();
    assert!(app.save_to(&path));
    app.model.set_notation(0, "Xx?");
    app.ask_first(then, &ctx);
    assert_eq!(app.pending_action(), Some(then));

    app.answer(Answer::Save, &ctx);

    assert_eq!(app.window.phase, Phase::Editing);
    assert!(app.window.question().is_none());
    assert_eq!(host.borrow().asked, []);
    assert_eq!(row(&app.model, 0)?.notation, "Xx?");
    assert!(app.is_edited());
    assert_eq!(status_text(&app)?, status);
    assert_eq!(storage::load(&path)?, playable);
    Ok(())
}

#[test]
fn saving_an_invalid_draft_does_not_quit() -> Result<(), Box<dyn Error>> {
    save_invalid_draft_before(
        Then::Quit,
        "Saved practice.json, without the invalid text in track 1. \
         Not closing: correct or discard that text",
    )
}

#[test]
fn saving_an_invalid_draft_does_not_open_another_file() -> Result<(), Box<dyn Error>> {
    save_invalid_draft_before(
        Then::Open,
        "Saved practice.json, without the invalid text in track 1. \
         Not opening another pattern: correct or discard that text",
    )
}

#[test]
fn a_menu_choice_is_ignored_while_the_quit_question_is_up() {
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    app.model.cycle_step(0, 1);
    app.perform(MenuAction::Quit, &ctx, Instant::now());
    for action in [
        MenuAction::Open,
        MenuAction::Save,
        MenuAction::Export(Export::Midi),
    ] {
        app.perform(action, &ctx, Instant::now());
    }
    assert_eq!(app.pending_action(), Some(Then::Quit));
    assert_eq!(host.borrow().asked, []);
}

#[test]
fn a_menu_choice_is_ignored_while_the_recovery_offer_is_up() {
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    app.recovered = Some(Model::default());
    for action in [
        MenuAction::Save,
        MenuAction::SaveAs,
        MenuAction::Export(Export::Wav),
        MenuAction::Export(Export::Overview),
        MenuAction::TogglePlay,
    ] {
        app.perform(action, &ctx, Instant::now());
    }
    assert_eq!(host.borrow().asked, []);
    assert!(!app.playback.is_settling());
}

/// A window with an export of `name` in `directory` started and not yet run.
fn exporting(directory: &Path, name: &str) -> (Harness<'static, DrumApp>, SharedHost) {
    let (app, host) = quiet_with_host();
    let mut harness = harness_for(app);
    harness.run();
    answer(&host, directory.join(name));
    harness.get_by_label("Export MIDI…").click();
    harness.run();
    assert_eq!(host.borrow().jobs.len(), 1);
    (harness, host)
}

fn close_while_hidden(harness: &mut Harness<'static, DrumApp>) -> Result<(), Box<dyn Error>> {
    let mut input = egui::RawInput::default();
    let root = egui::ViewportId::ROOT;
    let viewport = input.viewports.entry(root).or_default();
    viewport.minimized = Some(true);
    viewport.events.push(egui::ViewportEvent::Close);
    let output = harness.ctx.clone().run_logic(&input, |ctx| {
        eframe::App::logic(harness.state_mut(), ctx, &mut eframe::Frame::_new_kittest());
    });
    let commands = output
        .viewport_commands
        .get(&root)
        .ok_or("Quit went through while hidden")?;
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    assert!(!commands.contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn quitting_a_hidden_pattern_asks_about_its_edits() -> Result<(), Box<dyn Error>> {
    let mut harness = harness();
    harness.state_mut().model.cycle_step(0, 1);
    close_while_hidden(&mut harness)?;
    harness.run();
    harness.get_by_label("Unsaved changes");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().is_edited());
    assert_eq!(harness.state().window.phase, Phase::Editing);
    Ok(())
}

#[test]
fn quitting_a_hidden_pattern_waits_for_its_export() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "notes.mid");
    close_while_hidden(&mut harness)?;
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    fake::run_jobs(&host);
    harness.step();
    assert!(directory.path().join("notes.mid").exists());
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn closing_during_an_export_waits_for_it() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "late.mid");
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    harness.run();
    harness.get_by_label("Closing when the export has finished…");

    // Asking again keeps waiting.
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));

    fake::run_jobs(&host);
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(harness.state().window.phase, Phase::Closing);
    assert!(directory.path().join("late.mid").exists());
    // The close that the app sent is let through.
    press_close(&mut harness);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    Ok(())
}

#[test]
fn a_failed_export_keeps_the_window_that_waited_for_it_open() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "never.mid");
    let ctx = harness.ctx.clone();
    harness
        .state_mut()
        .perform(MenuAction::Quit, &ctx, Instant::now());
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    // The job is dropped without running: the export failed, so the
    // window stays open and says so.
    host.borrow_mut().jobs.clear();
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    Ok(())
}

#[test]
fn a_failed_export_keeps_the_window_open_when_discard_arrives_with_it() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "never.mid");
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Discard changes").click_accesskit();
    host.borrow_mut().jobs.clear();
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert!(harness.state().is_edited());
    assert!(harness.state().pending_action().is_none());
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    Ok(())
}

#[test]
fn a_window_command_cannot_hide_the_export_failure_that_arrives_with_it()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "fail.mid");
    host.borrow_mut().jobs.clear();
    harness.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn hidden_again_while_quit_waits_for_an_export() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "hidden.mid");
    press_close(&mut harness);
    harness.run();
    fake::run_jobs(&host);
    let mut input = egui::RawInput::default();
    let root = egui::ViewportId::ROOT;
    input.viewports.entry(root).or_default().occluded = Some(true);
    let output = harness.ctx.clone().run_logic(&input, |ctx| {
        eframe::App::logic(harness.state_mut(), ctx, &mut eframe::Frame::_new_kittest());
    });
    let commands = output
        .viewport_commands
        .get(&root)
        .ok_or("no visible frame for the result")?;
    assert!(commands.contains(&egui::ViewportCommand::Focus));
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

fn asking_to_quit() -> Harness<'static, DrumApp> {
    let mut harness = harness();
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Unsaved changes");
    harness
}

#[test]
fn covered_controls_cannot_edit_the_pattern_behind_discard() {
    let mut harness = asking_to_quit();
    let before = harness.state().model.clone();
    harness.get_by_label("Track 1 mute").click_accesskit();
    harness.run();
    assert_eq!(harness.state().model, before);
    harness
        .get_by_label("Track 1 notation")
        .set_text_value_accesskit("Xx.g");
    harness.run();
    assert_eq!(harness.state().model, before);
}

#[test]
fn covered_numbers_ignore_direct_edits_and_both_arrow_actions() {
    use egui::accesskit::{Action, ActionRequest};
    let mut harness = asking_to_quit();
    let before = harness.state().model.clone();
    let label = "Tempo in beats per minute";
    harness.get_by_label(label).set_value_accesskit(93.0);
    harness.run();
    assert_eq!(harness.state().model, before);
    for action in [Action::Increment, Action::Decrement] {
        let (target_node, target_tree) = harness.get_by_label(label).accesskit_node().locate();
        harness.event(egui::Event::AccessKitActionRequest(ActionRequest {
            action,
            target_node,
            target_tree,
            data: None,
        }));
        harness.run();
        assert_eq!(harness.state().model, before, "{action:?}");
    }
    harness
        .get_by_label("Master equalizer low")
        .set_value_accesskit(6.0);
    harness.run();
    assert_eq!(harness.state().model, before);
}

#[test]
fn an_open_list_cannot_change_a_track_under_the_discard_question() {
    let mut harness = harness();
    harness.state_mut().model.cycle_step(0, 1);
    harness.get_by_label("Track 1 instrument").click();
    harness.run();
    let press = delayed_click(harness.get_by_label("Cowbell"));
    let before = harness.state().model.clone();
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Unsaved changes");
    harness.event(press);
    harness.run();
    assert_eq!(harness.state().model, before);
}

#[test]
fn a_repeated_close_cannot_outlive_escape_on_the_quit_question() {
    let mut harness = asking_to_quit();
    harness.input_mut().events.push(key_down(egui::Key::Escape));
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    harness.run();
    assert!(harness.state().pending_action().is_none());
    assert_eq!(harness.state().window.phase, Phase::Editing);
}

fn failing_export_with(
    press: impl FnOnce(&mut Harness<'static, DrumApp>),
) -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "fail.mid");
    press(&mut harness);
    host.borrow_mut().jobs.clear();
    harness.run();
    check_failed_export(&harness, &host)
}

fn check_failed_export(
    harness: &Harness<'static, DrumApp>,
    host: &SharedHost,
) -> Result<(), Box<dyn Error>> {
    assert_eq!(host.borrow().asked.len(), 1);
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert!(harness.state().pending_action().is_none());
    Ok(())
}

// A click following a digit reaches the next pass.
fn type_before_click(harness: &mut Harness<'static, DrumApp>) {
    harness.get_by_label("Tempo in beats per minute").click();
    harness.run();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("93".into()));
}

fn click_while_exporting(label: &str) -> Result<(), Box<dyn Error>> {
    for typing in [false, true] {
        failing_export_with(|harness| {
            if typing {
                type_before_click(harness);
            }
            harness.get_by_label(label).click_accesskit();
        })?;
    }
    Ok(())
}

#[test]
fn a_disabled_export_cannot_retry_when_the_failure_arrives() -> Result<(), Box<dyn Error>> {
    click_while_exporting("Export MIDI…")
}

#[test]
fn a_menu_export_cannot_retry_when_the_failure_arrives() -> Result<(), Box<dyn Error>> {
    let (sender, receiver) = std::sync::mpsc::channel();
    sender.send(MenuAction::Export(Export::Midi))?;
    failing_export_with(|harness| {
        harness.state_mut().menu_events = Some(receiver);
    })
}

#[test]
fn an_earlier_press_on_export_cannot_retry_before_the_result_is_shown() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    for typing in [true, false] {
        let (mut harness, menu, _output, host) = with_menu();
        let button = "Export MIDI…";
        let press = delayed_click(harness.get_by_label(button));
        answer(&host, directory.path().join("fail.mid"));
        menu.send(MenuAction::Export(Export::Midi))?;
        harness.step();
        assert_eq!(host.borrow().jobs.len(), 1);
        if typing {
            type_before_click(&mut harness);
        }
        host.borrow_mut().jobs.clear();
        harness.input_mut().events.push(press);
        harness.run();
        check_failed_export(&harness, &host)?;
        harness.get_by_label(button).click_accesskit();
        harness.run();
        assert_eq!(host.borrow().asked.len(), 2);
    }
    Ok(())
}

#[test]
fn dismissing_the_progress_notice_cannot_dismiss_an_incoming_failure() -> Result<(), Box<dyn Error>>
{
    click_while_exporting(Topic::Export.dismiss_name())
}

#[test]
fn repeated_close_requests_keep_the_first_position_in_the_queue() {
    let mut window = super::closing::Window::default();
    window.request_quit();
    window.deferred.push(MenuAction::Undo);
    window.request_quit();
    assert_eq!(window.deferred, [MenuAction::Quit, MenuAction::Undo]);
}

#[test]
fn an_export_failure_cancels_quit_waiting_for_a_tempo_edit() -> Result<(), Box<dyn Error>> {
    failing_export_with(|harness| {
        harness.get_by_label("Tempo in beats per minute").click();
        harness.run();
        harness.event(egui::Event::Text("93".into()));
        harness.state_mut().window.request_quit();
    })
}

#[test]
fn an_export_failure_dismissing_quit_keeps_covered_controls_inactive() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "fail.mid");
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Unsaved changes");
    let before = harness.state().model.clone();
    let asked = host.borrow().asked.len();
    harness.state_mut().window.deferred.push(MenuAction::SaveAs);
    harness.get_by_label("Track 1 mute").click_accesskit();
    host.borrow_mut().jobs.clear();
    harness.run();
    assert_eq!(host.borrow().asked.len(), asked);
    assert_eq!(harness.state().model, before);
    assert!(harness.state().pending_action().is_none());
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    Ok(())
}

#[test]
fn quitting_while_hidden_cannot_hide_a_failed_export() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "never.mid");
    close_while_hidden(&mut harness)?;
    host.borrow_mut().jobs.clear();
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn a_close_waiting_for_export_sees_the_last_tempo_digit() -> Result<(), Box<dyn Error>> {
    for same_frame in [false, true] {
        let directory = tempfile::tempdir()?;
        let (mut harness, host) = exporting(directory.path(), "after.mid");
        press_close(&mut harness);
        harness.run();
        harness.get_by_label("Tempo in beats per minute").click();
        harness.run();
        harness.event(egui::Event::Text("9".into()));
        harness.step();
        harness.event(egui::Event::Text("3".into()));
        if !same_frame {
            harness.step();
        }
        fake::run_jobs(&host);
        harness.step();
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        harness.run();
        assert_eq!(harness.state().model.bpm.bpm(), 93);
        assert_eq!(harness.state().pending_action(), Some(Then::Quit));
        harness.get_by_label("Unsaved changes");
    }
    Ok(())
}

#[test]
fn a_change_made_while_waiting_to_close_is_asked_about() -> Result<(), Box<dyn Error>> {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let (mut harness, host) = exporting(directory.path(), "late.mid");
    harness.state_mut().copy = syzygy_document::recovery::prepare(Some(recovery.clone())).copy;
    // Changes are asked about first; only then is the export waited for.
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.run();
    assert!(matches!(
        harness.state().window.phase,
        Phase::AfterExport(_)
    ));
    // What was given up is not kept if the system ends the app now.
    harness.state_mut().on_exit();
    assert!(!recovery.exists());
    // A later change is.
    harness.state_mut().model.cycle_step(0, 1);
    harness.state_mut().on_exit();
    assert!(recovery.exists());

    fake::run_jobs(&host);
    harness.run();
    assert!(matches!(harness.state().window.phase, Phase::Asking(_)));
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.get_by_label("Unsaved changes");
    Ok(())
}

#[test]
fn an_edit_in_the_frame_an_export_ends_is_asked_about() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "late.mid");
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Track 1 notation").focus();
    harness.run();
    assert!(matches!(
        harness.state().window.phase,
        Phase::AfterExport(_)
    ));
    let before = harness.state().model.clone();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("x".to_owned()));
    fake::run_jobs(&host);
    harness.step();
    assert_ne!(harness.state().model, before);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    // Let the field commit the last key before making the decision.
    harness.step();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.run();
    harness.get_by_label("Unsaved changes");
    Ok(())
}

#[test]
fn opening_another_file_while_waiting_to_close_keeps_the_window() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "late.mid");
    let ctx = harness.ctx.clone();
    press_close(&mut harness);
    harness
        .state_mut()
        .perform(MenuAction::Open, &ctx, Instant::now());
    fake::run_jobs(&host);
    harness.step();
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

/// Asks the window to close, as its close button does.
pub(super) fn press_close(harness: &mut Harness<'static, DrumApp>) {
    harness
        .input_mut()
        .viewports
        .entry(egui::ViewportId::ROOT)
        .or_default()
        .events
        .push(egui::ViewportEvent::Close);
    harness.step();
}

/// An edited window that has a file, with the question about opening another one on screen.
fn asking_about_open() -> Result<(Harness<'static, DrumApp>, SharedHost, PathBuf), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    // The directory is kept for the whole test run's lifetime by leaking its path.
    let path = directory.keep().join("kept.json");
    let (app, host) = quiet_with_host();
    let mut harness = harness_for(app);
    answer(&host, path.clone());
    harness.get_by_label("Save as…").click();
    harness.run();
    harness.state_mut().model.cycle_step(0, 1);
    host.borrow_mut().asked.clear();
    harness.get_by_label("Open…").click();
    harness.run();
    Ok((harness, host, path))
}

#[test]
fn opening_with_unsaved_changes_asks_first() -> Result<(), Box<dyn Error>> {
    let (harness, host, _path) = asking_about_open()?;
    harness.get_by_label("Unsaved changes");
    harness.get_by_label("Save changes");
    harness.get_by_label("Discard changes");
    harness.get_by_label("Cancel");
    // No file dialog was shown yet.
    assert_eq!(host.borrow().asked, []);
    Ok(())
}

#[test]
fn cancelling_the_question_changes_nothing() -> Result<(), Box<dyn Error>> {
    let (mut harness, host, _path) = asking_about_open()?;
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.query_by_label("Unsaved changes").is_none());
    assert_eq!(host.borrow().asked, []);
    assert!(harness.state().is_edited());
    Ok(())
}

#[test]
fn discarding_the_changes_goes_on_to_open() -> Result<(), Box<dyn Error>> {
    let (mut harness, host, path) = asking_about_open()?;
    answer(&host, path);
    harness.get_by_label("Discard changes").click();
    harness.run();
    assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
    assert!(!harness.state().is_edited());
    harness.get_by_label("Opened kept.json");
    Ok(())
}

#[test]
fn saving_the_changes_goes_on_to_open() -> Result<(), Box<dyn Error>> {
    let (mut harness, host, path) = asking_about_open()?;
    let edited = harness.state().model.clone();
    let other = path.with_file_name("other.json");
    assert_ne!(storage::load(&path)?, edited);
    storage::save(&other, &four_tracks())?;
    answer(&host, other);
    harness.get_by_label("Save changes").click();
    harness.run();
    // The edit went to the current file, then the dialog asked for the file to open.
    assert_eq!(storage::load(&path)?, edited);
    assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
    harness.get_by_label("Opened other.json");
    Ok(())
}

#[test]
fn a_save_that_fails_keeps_the_question_from_going_on() -> Result<(), Box<dyn Error>> {
    let (mut harness, host, _path) = asking_about_open()?;
    // The current file's folder is gone, so saving fails.
    harness.state_mut().save_point = SavePoint::File {
        path: PathBuf::from("/nonexistent-folder/kept.json"),
        holds: four_tracks(),
    };
    harness.get_by_label("Save changes").click();
    harness.run();
    assert_eq!(host.borrow().asked, []);
    assert!(harness.state().is_edited());
    assert!(harness.query_by_label("Unsaved changes").is_none());
    harness.get_by_label_contains("Could not save kept.json");
    Ok(())
}

#[test]
fn opening_without_changes_does_not_ask() {
    let (app, _output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    harness.get_by_label("Open…").click();
    harness.run();
    assert!(harness.query_by_label("Unsaved changes").is_none());
    assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
}

#[test]
fn closing_the_window_with_unsaved_changes_asks_first() {
    let mut harness = harness();
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    harness.run();
    harness.get_by_label("Unsaved changes");

    // Cancel: the window stays.
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(harness.state().window.phase, Phase::Editing);
    assert!(harness.query_by_label("Unsaved changes").is_none());

    // Discard: the window closes, and the close request that follows is let through.
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(harness.state().window.phase, Phase::Closing);
    press_close(&mut harness);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
}

#[test]
fn closing_a_resumed_draft_only_asks_about_new_edits() {
    let resumed = || {
        let mut window = harness();
        let app = window.state_mut();
        app.model.set_notation(0, "X?");
        app.save_point = SavePoint::Resumed(app.model.clone());
        window
    };
    closes_without_a_question(resumed());

    let mut harness = resumed();
    harness.state_mut().model.set_notation(0, "X??");
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    harness.run();
    harness.get_by_label("Unsaved changes");
}

fn closes_without_a_question(mut harness: Harness<'static, DrumApp>) {
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert!(harness.query_by_label("Unsaved changes").is_none());
    press_close(&mut harness);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
}

#[test]
fn an_approved_close_cannot_start_another_export() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, host) = quiet_with_host();
    let mut harness = harness_for(app);
    harness.run();
    press_close(&mut harness);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    answer(&host, directory.path().join("late.mid"));
    harness.get_by_label("Export MIDI…").click_accesskit();
    press_close(&mut harness);
    assert!(host.borrow().jobs.is_empty());
    assert_eq!(host.borrow().asked, []);
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    Ok(())
}

#[test]
fn closing_the_window_without_changes_just_closes() {
    closes_without_a_question(harness());
}

#[test]
fn quit_from_the_menu_goes_through_the_same_question() -> Result<(), Box<dyn Error>> {
    let (app, _output, host) = with_sound();
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut harness = harness_for(app.with_menu_events(receiver));
    harness.step();
    // Nothing to lose: it closes at once.
    sender.send(MenuAction::Quit)?;
    harness.step();
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));

    // With changes it asks, and Save and then close.
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("last.json");
    let (app, _output, host2) = with_sound();
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut harness = harness_for(app.with_menu_events(receiver));
    harness.state_mut().model.cycle_step(0, 1);
    sender.send(MenuAction::Quit)?;
    harness.run();
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    answer(&host2, path.clone());
    harness.get_by_label("Save changes").click();
    harness.step();
    assert!(path.exists());
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(host.borrow().asked, []);
    Ok(())
}

#[test]
fn answering_when_nothing_was_asked_does_nothing() {
    let mut app = quiet();
    app.answer(Answer::Discard, &egui::Context::default());
    assert_eq!(app.window.phase, Phase::Editing);
}

#[test]
fn space_does_not_play_while_the_question_is_open() -> Result<(), Box<dyn Error>> {
    let (mut harness, _host, _path) = asking_about_open()?;
    harness.key_press(egui::Key::Space);
    harness.step();
    harness.get_by_label("Play");
    Ok(())
}

/// Starts the app with its own files in the folder `data`.
fn launched(data: &Path) -> DrumApp {
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.to_owned());
    DrumApp::new(Box::new(fake::FakeHost(host)))
}

#[test]
fn a_file_that_cannot_be_opened_again_is_named() -> Result<(), Box<dyn Error>> {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    let file = folder.path().join("groove.json");
    let mut app = launched(&data);
    assert!(app.save_to(&file));
    app.window.phase = Phase::Closing;
    eframe::App::on_exit(&mut app);
    drop(app);
    assert!(launched(&data).notices.about(Topic::Storage).is_none());

    std::fs::write(&file, "{ oops")?;
    let app = launched(&data);
    let told = app.notices.about(Topic::Storage);
    let text = &told.ok_or("nothing was told")?.text;
    assert!(
        text.starts_with("Could not open groove.json again: "),
        "{text}"
    );
    assert!(app.save_point.path().is_none());
    Ok(())
}

#[test]
fn a_pattern_is_not_saved_over_the_recovery_copy() -> Result<(), Box<dyn Error>> {
    let folder = tempfile::tempdir()?;
    let copy = folder.path().join("recovery.json");
    let mut model = four_tracks();
    model.cycle_step(0, 1);
    storage::save(&copy, &model)?;
    let mut app = launched(folder.path());
    app.settle_offer(super::closing::Offer::Restore);
    assert!(!app.save_to(&copy));
    assert!(status_text(&app)?.contains("Choose another name"));
    assert!(app.is_edited());
    assert_eq!(storage::load(&copy)?, model);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_looked_at_is_not_called_changed() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("groove.json");
    let mut app = quiet();
    assert!(app.save_to(&file));
    app.model.cycle_step(0, 1);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o200))?;
    assert!(!app.save(&egui::Context::default()));
    let text = status_text(&app)?;
    assert!(
        text.starts_with("Did not save groove.json: could not see whether"),
        "{text}"
    );
    Ok(())
}

#[test]
fn a_draft_that_cannot_be_kept_is_not_promised() -> Result<(), Box<dyn Error>> {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    for (blocked, expected) in [(false, "will try to reopen"), (true, "will lose")] {
        let mut app = launched(&data);
        app.model.cycle_step(0, 1);
        if blocked {
            // Nothing can be written in the folder: it is none.
            std::fs::remove_dir_all(&data)?;
            std::fs::write(&data, "")?;
        }
        app.ask_first(Then::Quit, &egui::Context::default());
        let hint = app
            .window
            .question()
            .and_then(|question| question.discard_hint);
        assert!(hint.is_some_and(|hint| hint.contains(expected)), "{hint:?}");
    }
    Ok(())
}

#[test]
fn quit_takes_over_open() -> Result<(), Box<dyn Error>> {
    let (mut harness, host, _path) = asking_about_open()?;
    assert_eq!(harness.state().pending_action(), Some(Then::Open));
    let old = delayed_click(harness.get_by_label("Discard changes"));
    press_close(&mut harness);
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.event(old);
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.get_by_label("Discard changes").click();
    harness.step();
    assert_eq!(harness.state().window.phase, Phase::Closing);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    assert_eq!(host.borrow().asked, []);
    Ok(())
}

#[test]
fn covered_notation_is_read_only() {
    let mut harness = asking_to_quit();
    let name = "Track 1 notation";
    assert!(harness.get_by_label(name).accesskit_node().is_read_only());
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(!harness.get_by_label(name).accesskit_node().is_read_only());
}

#[test]
fn a_discard_cannot_answer_a_later_quit_question() {
    let mut harness = asking_to_quit();
    let old = delayed_click(harness.get_by_label("Discard changes"));
    harness.get_by_label("Cancel").click();
    harness.run();
    harness.get_by_label("Track 1 mute").click();
    harness.run();
    press_close(&mut harness);
    harness.run();
    harness.event(old);
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    harness.get_by_label("Discard changes").click_accesskit();
    harness.step();
    assert!(matches!(harness.state().window.phase, Phase::Closing));
}
#[test]
fn quit_during_open_when_export_fails_keeps_the_open_question() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, host) = exporting(directory.path(), "never.mid");
    harness.state_mut().model.cycle_step(0, 1);
    harness.get_by_label("Open…").click();
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Open));
    close_while_hidden(&mut harness)?;
    host.borrow_mut().jobs.clear();
    harness.run();
    harness.get_by_label("Unsaved changes");
    assert_eq!(harness.state().pending_action(), Some(Then::Open));
    assert_eq!(
        status_text(harness.state())?,
        "The export stopped before it was finished"
    );
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(harness.state().pending_action().is_none());
    assert_eq!(harness.state().window.phase, Phase::Editing);
    Ok(())
}

#[test]
fn menu_quit_takes_over_open_without_enabling_the_editor() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, _output, host) = with_menu();
    harness.state_mut().model.cycle_step(0, 1);
    menu.send(MenuAction::Open)?;
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Open));
    let before = harness.state().model.clone();
    harness.get_by_label("Track 1 mute").click_accesskit();
    menu.send(MenuAction::Quit)?;
    harness.step();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert_eq!(harness.state().model, before);
    assert_eq!(host.borrow().asked, []);
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(harness.state().model, before);
    assert!(harness.state().pending_action().is_none());
    Ok(())
}

#[test]
fn system_exit_before_a_quit_decision_keeps_the_edits() -> Result<(), Box<dyn Error>> {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    for question in [None, Some(Then::Open), Some(Then::Quit)] {
        let path = directory.path().join(format!("{question:?}.json"));
        let mut harness = harness();
        harness.state_mut().copy = syzygy_document::recovery::prepare(Some(path.clone())).copy;
        harness.state_mut().model.cycle_step(0, 1);
        if let Some(then) = question {
            let ctx = harness.ctx.clone();
            harness.state_mut().ask_first(then, &ctx);
        } else {
            close_while_hidden(&mut harness)?;
        }
        let expected = harness.state().model.clone();
        harness.state_mut().on_exit();
        drop(harness);
        assert_eq!(
            syzygy_document::recovery::prepare(Some(path)).offer,
            Some(expected)
        );
    }
    Ok(())
}

#[test]
fn the_first_menu_request_decides_whether_undo_belongs_to_the_text_field()
-> Result<(), Box<dyn Error>> {
    for quit_first in [false, true] {
        let (mut harness, menu, _output, _host) = with_menu();
        harness.get_by_label("Track 2 mute").click();
        harness.run();
        let before = harness.state().model.clone();
        harness.get_by_label("Track 1 notation").click();
        harness.run();
        harness.event(egui::Event::Text("xx".into()));
        let mut actions = [MenuAction::Undo, MenuAction::Quit];
        if quit_first {
            actions.reverse();
        }
        for action in actions {
            menu.send(action)?;
        }
        for _ in 0..8 {
            harness.step();
        }
        assert_eq!(harness.state().pending_action(), Some(Then::Quit));
        assert_eq!(harness.state().model, before);
        // Undo before Quit belongs to the field, leaving the pattern history alone.
        assert_eq!(harness.state().history.can_redo(), quit_first);
    }
    Ok(())
}

#[test]
fn restoring_by_keyboard_before_quit_still_protects_the_restored_edits() {
    let mut harness = harness();
    let mut recovered = harness.state().model.clone();
    recovered.cycle_step(0, 1);
    harness.state_mut().recovered = Some(recovered.clone());
    harness.run();
    harness.get_by_label("Restore it").focus();
    harness.run();
    harness.input_mut().events.push(key_down(egui::Key::Enter));
    press_close(&mut harness);
    for _ in 0..6 {
        harness.step();
    }
    assert_eq!(harness.state().model, recovered);
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
}

#[test]
fn closing_at_the_offer_cannot_consume_a_late_restore_or_discard() {
    for button in ["Restore it", "Discard it"] {
        let mut harness = harness();
        let before = harness.state().model.clone();
        let mut recovered = before.clone();
        recovered.cycle_step(0, 1);
        harness.state_mut().recovered = Some(recovered.clone());
        harness.run();
        harness.get_by_label(button).click_accesskit();
        press_close(&mut harness);
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(harness.state().recovered, Some(recovered));
        assert_eq!(harness.state().model, before);
    }
}
#[test]
fn a_keyboard_open_on_the_close_frame_cannot_swallow_quit() {
    let mut harness = harness();
    harness.state_mut().model.cycle_step(0, 1);
    harness.run();
    harness.get_by_label("Open…").focus();
    harness.run();
    harness.input_mut().events.push(key_down(egui::Key::Enter));
    press_close(&mut harness);
    assert_eq!(harness.state().pending_action(), Some(Then::Open));
    harness.run();
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
}

#[test]
fn a_second_hidden_quit_keeps_the_export_agreement_on_system_exit() -> Result<(), Box<dyn Error>> {
    use eframe::App as _;
    let directory = tempfile::tempdir()?;
    let recovery = directory.path().join("recovery.json");
    let (mut harness, _host) = exporting(directory.path(), "late.mid");
    harness.state_mut().copy = syzygy_document::recovery::prepare(Some(recovery.clone())).copy;
    harness.state_mut().model.cycle_step(0, 1);
    press_close(&mut harness);
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.run();
    close_while_hidden(&mut harness)?;
    harness.state_mut().on_exit();
    assert!(!recovery.exists());

    harness.state_mut().model.cycle_step(0, 2);
    let latest = harness.state().model.clone();
    harness.state_mut().on_exit();
    drop(harness);
    assert_eq!(
        syzygy_document::recovery::prepare(Some(recovery)).offer,
        Some(latest)
    );
    Ok(())
}

#[test]
fn menu_quit_follows_even_a_later_save_in_the_same_frame() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("practice.json");
    let (mut harness, menu, _output, _host) = with_menu();
    assert!(harness.state_mut().save_to(&path));
    harness.state_mut().model.cycle_step(0, 1);
    let edited = harness.state().model.clone();
    menu.send(MenuAction::Quit)?;
    menu.send(MenuAction::Save)?;
    harness.step();
    assert_eq!(storage::load(&path)?, edited);
    assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn menu_quit_asks_about_a_track_removed_in_the_same_frame() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, _output, _host) = with_menu();
    harness.run();
    let before = harness.state().model.rows.len();
    menu.send(MenuAction::Quit)?;
    harness.get_by_label("Remove track 1").click_accesskit();
    harness.step();
    assert_eq!(harness.state().model.rows.len() + 1, before);
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn menu_quit_asks_about_a_wav_chosen_in_the_same_frame() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let file = super::test_support::write_wav(directory.path(), "mine.wav")?;
    let (mut harness, menu, _output, host) = with_menu();
    harness.get_by_label("Track 2 sound").click();
    harness.run();
    answer(&host, file.clone());
    menu.send(MenuAction::Quit)?;
    harness.get_by_label("Load WAV…").click_accesskit();
    harness.step();
    assert_eq!(
        row(&harness.state().model, 1)?.sound.file.as_ref(),
        Some(&file)
    );
    assert_eq!(harness.state().pending_action(), Some(Then::Quit));
    assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[cfg(unix)]
#[test]
fn discard_checks_the_draft_even_in_a_writable_folder() -> Result<(), Box<dyn Error>> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};
    for encodable in [true, false] {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        let data = root.join("data");
        let ctx = egui::Context::default();
        let mut app = launched(&data);
        let file = root.join("original.json");
        assert!(app.save_to(&file));
        let before = std::fs::read(&file)?;
        app.window.phase = Phase::Closing;
        eframe::App::on_exit(&mut app);
        drop(app);
        let mut app = launched(&data);
        let session = data.join(storage::session::FILE_NAME);
        let prior = std::fs::read(&session)?;
        let wav = if encodable {
            super::test_support::write_wav(root, "regular.wav")?
        } else {
            // Some filesystems reject this name before the session writer sees it.
            root.join(OsStr::from_bytes(b"sample-\xff.wav"))
        };
        app.set_custom_sound(0, wav);
        app.model.set_notation(0, "Xx?");
        app.ask_first(Then::Quit, &ctx);
        let hint = app
            .window
            .question()
            .and_then(|q| q.discard_hint)
            .ok_or("missing hint")?;
        let expected = if encodable {
            "will try to reopen"
        } else {
            "will lose these changes"
        };
        assert!(hint.contains(expected), "{hint}");
        assert_eq!(std::fs::read(&session)?, prior);
        app.answer(Answer::Discard, &ctx);
        eframe::App::on_exit(&mut app);
        drop(app);
        assert_eq!(std::fs::read(&file)?, before);
        let after = launched(&data);
        assert!(after.recovered.is_none());
        if encodable {
            assert!(after.save_point.path().is_none());
            assert_eq!(row(&after.model, 0)?.notation, "Xx?");
        } else {
            assert_eq!(std::fs::read(&session)?, prior);
            assert_eq!(after.save_point.path(), Some(file.as_path()));
        }
    }
    Ok(())
}

#[test]
fn waiting_to_quit_blocks_new_starts_until_the_export_fails() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let (app, output, host) = super::test_support::with_sound_for(model);
    let mut h = harness_for(app);
    h.set_size(egui::vec2(1100.0, 1700.0));
    h.run();
    h.get_by_label("Track 1 edit the instrument").click();
    h.run();
    answer(&host, dir.path().join("waiting.mid"));
    h.get_by_label("Export MIDI…").click();
    h.run();
    press_close(&mut h);
    h.run();
    assert!(matches!(h.state().window.phase, Phase::AfterExport(_)));
    for label in ["Play", "Track 1 listen"] {
        assert!(
            h.get_by_label(label).accesskit_node().is_disabled(),
            "{label}"
        );
    }
    output.borrow_mut().transport = syzygy_audio::Transport::Playing;
    h.step();
    assert!(!h.get_by_label("Stop").accesskit_node().is_disabled());
    h.get_by_label("Stop").click();
    h.run();
    assert!(output.borrow().calls.contains(&fake::Call::Stop));
    output.borrow_mut().transport = syzygy_audio::Transport::Stopped;
    host.borrow_mut().jobs.clear();
    h.run_steps(3);
    for label in ["Play", "Track 1 listen"] {
        assert!(
            !h.get_by_label(label).accesskit_node().is_disabled(),
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn a_play_behind_a_field_edit_cannot_survive_quit_and_export_failure() -> Result<(), Box<dyn Error>>
{
    for space in [true, false] {
        let dir = tempfile::tempdir()?;
        let (mut h, menu, output, host) = with_menu();
        answer(&host, dir.path().join("waiting.mid"));
        menu.send(MenuAction::Export(crate::menu::Export::Midi))?;
        h.run();
        assert_eq!(host.borrow().jobs.len(), 1);
        host.borrow_mut().jobs.clear();
        let event = if space {
            super::test_support::space_bar()
        } else {
            menu.send(MenuAction::TogglePlay)?;
            egui::Event::Text("x".into())
        };
        menu.send(MenuAction::Quit)?;
        h.input_mut().events.push(event);
        h.run_steps(3);
        assert_eq!(h.state().window.phase, Phase::Editing);
        assert!(
            !output.borrow().calls.contains(&fake::Call::Play),
            "space={space}"
        );
        menu.send(MenuAction::TogglePlay)?;
        h.run_steps(2);
        assert!(output.borrow().calls.contains(&fake::Call::Play));
    }
    Ok(())
}

#[test]
fn a_menu_play_during_quit_cannot_survive_the_export_error() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let (mut h, menu, output, host) = with_menu();
    answer(&host, dir.path().join("waiting.mid"));
    h.get_by_label("Export MIDI…").click();
    h.run();
    press_close(&mut h);
    h.run();
    assert!(matches!(h.state().window.phase, Phase::AfterExport(_)));
    host.borrow_mut().jobs.clear();
    menu.send(MenuAction::TogglePlay)?;
    h.input_mut().events.push(egui::Event::Text("x".into()));
    h.run_steps(3);
    assert_eq!(h.state().window.phase, Phase::Editing);
    assert!(!output.borrow().calls.contains(&fake::Call::Play));
    menu.send(MenuAction::TogglePlay)?;
    h.run_steps(2);
    assert!(output.borrow().calls.contains(&fake::Call::Play));
    Ok(())
}
