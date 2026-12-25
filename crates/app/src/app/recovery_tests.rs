//! Tests of the copy of unsaved changes that is kept while the app runs.

use std::error::Error;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::closing::Answer;
use super::test_support::quit;
use super::ui_tests::{repaint_delay, window};
use super::{DrumApp, Then};
use crate::fake::{self, FakeHost, SharedHost};
use crate::recovery::{self, COPY_DELAY, Found};
use syzygy::model::Model;
use syzygy::notice::Level;

type TestResult = Result<(), Box<dyn Error>>;

/// A window that keeps its files in `folder`, with a sound output, so that it
/// stands still once nothing is left to do.
fn launched(folder: &Path) -> (Harness<'static, DrumApp>, SharedHost) {
    let host = fake::host([Ok(fake::output())]);
    host.borrow_mut().data_folder = Some(folder.to_owned());
    let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    (harness, host)
}

/// Changes a step of the first groove, as a click does.
fn change(harness: &mut Harness<'static, DrumApp>) {
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
}

/// Accepts the offer to restore.
fn restore(harness: &mut Harness<'static, DrumApp>) {
    harness.get_by_label("Restore it").hover();
    harness.run();
    harness.get_by_label("Restore it").click();
    harness.run();
}

/// Lets `time` pass and draws the window.
fn pass(harness: &mut Harness<'static, DrumApp>, host: &SharedHost, time: Duration) {
    fake::advance(host, time);
    harness.step();
    harness.run();
}

/// What the copy in `folder` offers.
fn copy_in(folder: &Path) -> Found {
    recovery::read(&folder.join(recovery::FILE_NAME))
}

#[test]
fn a_change_is_offered_after_a_crash() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    assert_eq!(copy_in(folder.path()), Found::Nothing);
    pass(&mut harness, &host, COPY_DELAY);
    let lost = harness.state().model.clone();
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost.clone()));

    // The app ends without a word.
    drop(harness);
    let (mut next, _) = launched(folder.path());
    next.get_by_label("Syzygy ended while the pattern had changes that were not saved.");
    restore(&mut next);
    assert_eq!(next.state().model, lost);
    Ok(())
}

#[test]
fn an_idle_window_wakes_once_to_write_the_copy() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
    change(&mut harness);
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(COPY_DELAY));
    pass(&mut harness, &host, COPY_DELAY);
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(Duration::MAX));
    Ok(())
}

#[test]
fn a_hidden_window_writes_the_copy_as_well() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    let lost = harness.state().model.clone();

    // Of a hidden window eframe runs only `logic`, and each run uses up the
    // wake-up that was asked for before.
    let ctx = egui::Context::default();
    let (sender, wakes) = std::sync::mpsc::channel();
    ctx.set_request_repaint_callback(move |info| {
        // Only the test itself listens.
        let _ = sender.send(info.delay);
    });
    let mut run = || {
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            eframe::App::logic(harness.state_mut(), ctx, &mut eframe::Frame::_new_kittest());
        });
        wakes.try_iter().collect::<Vec<_>>()
    };
    // A new context asks for one frame of its own.
    run();
    fake::advance(&host, Duration::from_secs(2));
    assert_eq!(run(), [COPY_DELAY.saturating_sub(Duration::from_secs(2))]);
    assert_eq!(copy_in(folder.path()), Found::Nothing);
    fake::advance(&host, COPY_DELAY);
    assert_eq!(run(), []);
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost));
    Ok(())
}

#[test]
fn saving_or_undoing_the_changes_removes_the_copy_at_once() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(copy_in(folder.path()), Found::Nothing);

    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    assert!(folder.path().join(recovery::FILE_NAME).exists());
    let file = folder.path().join("groove.json");
    host.borrow_mut().answers.push_back(file);
    harness.get_by_label("Save as…").click();
    harness.run();
    assert_eq!(copy_in(folder.path()), Found::Nothing);
    Ok(())
}

#[test]
fn quitting_with_discard_leaves_only_the_session() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    let ctx = harness.ctx.clone();
    harness.state_mut().ask_first(Then::Quit, &ctx);
    harness.state_mut().answer(Answer::Discard, &ctx);
    quit(harness.state_mut());
    assert_eq!(copy_in(folder.path()), Found::Nothing);
    assert!(folder.path().join("last-session.json").exists());
    Ok(())
}

#[test]
fn a_copy_stays_when_discarded_changes_have_no_session_to_go_to() -> TestResult {
    let folder = tempfile::tempdir()?;
    std::fs::create_dir(folder.path().join("last-session.json"))?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    let ctx = harness.ctx.clone();
    harness.state_mut().ask_first(Then::Quit, &ctx);
    harness.state_mut().answer(Answer::Discard, &ctx);
    let lost = harness.state().model.clone();
    quit(harness.state_mut());
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost));
    Ok(())
}

#[test]
fn a_quit_by_the_system_keeps_the_newest_state_without_waiting() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = launched(folder.path());
    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    harness.get_by_label("Track 3 step 3: rest").click();
    harness.run();
    let lost = harness.state().model.clone();
    quit(harness.state_mut());
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost));
    Ok(())
}

#[test]
fn newer_changes_of_a_restored_pattern_replace_the_copy() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut lost = Model::default();
    lost.cycle_step(0, 1);
    recovery::write(&folder.path().join(recovery::FILE_NAME), &lost)?;
    let (mut harness, host) = launched(folder.path());

    // The copy is left alone while the offer is on screen.
    pass(&mut harness, &host, COPY_DELAY);
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost.clone()));
    restore(&mut harness);
    assert_eq!(copy_in(folder.path()), Found::Pattern(lost.clone()));

    change(&mut harness);
    pass(&mut harness, &host, COPY_DELAY);
    let newer = harness.state().model.clone();
    assert_ne!(newer, lost);
    drop(harness);
    assert_eq!(copy_in(folder.path()), Found::Pattern(newer));
    Ok(())
}

#[test]
fn a_second_syzygy_leaves_the_copy_of_the_first_alone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut first, first_host) = launched(folder.path());
    change(&mut first);
    pass(&mut first, &first_host, COPY_DELAY);
    let kept = first.state().model.clone();

    let (mut second, second_host) = launched(folder.path());
    assert!(second.query_by_label("Unsaved pattern").is_none());
    let told = second.state().shown().ok_or("nothing was told")?;
    assert_eq!(
        (told.level, told.text.as_str()),
        (
            Level::Error,
            "Another Syzygy is open, so this one keeps no copy of unsaved changes"
        )
    );
    second.get_by_label("Track 1 step 2: rest").click();
    second.run();
    pass(&mut second, &second_host, COPY_DELAY);
    let copy = folder.path().join(recovery::FILE_NAME);
    assert!(!second.state_mut().save_to(&copy));
    quit(second.state_mut());
    assert_eq!(copy_in(folder.path()), Found::Pattern(kept));
    Ok(())
}
