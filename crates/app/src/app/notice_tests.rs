//! Tests of what the window tells the user, and for how long.

use std::error::Error;
use std::time::Duration;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use super::DrumApp;
use super::test_support::{answer, quiet_with_host, silent_with_host, with_sound};
use super::ui_tests::window;
use crate::fake::{self, FakeHost, SharedHost};
use crate::menu::{Export, MenuAction};
use syzygy::notice::{Notice, SHOWN_FOR, Topic};
use syzygy_document::fixtures::four_tracks;

type TestResult = Result<(), Box<dyn Error>>;

const NO_SOUND: &str = "No sound: no audio output device available. You can still edit patterns.";

fn shown((app, host): (DrumApp, SharedHost)) -> (Harness<'static, DrumApp>, SharedHost) {
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    (harness, host)
}

/// The time that the window waits before it draws itself again.
fn wait(harness: &Harness<'_, DrumApp>) -> Option<Duration> {
    let window = harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT);
    window.map(|window| window.repaint_delay)
}

#[test]
fn a_message_and_a_warning_go_away_by_themselves_and_an_error_does_not() -> TestResult {
    for (notice, stays) in [
        (Notice::info("Saved pattern.json"), false),
        (Notice::warning("Saved, but not all"), false),
        (Notice::error("Could not save"), true),
    ] {
        let (app, _output, host) = with_sound();
        let (mut harness, host) = shown((app, host));
        harness.state_mut().tell(notice.clone());
        harness.run();
        assert!(harness.query_by_label(&notice.text).is_some());
        // Nobody may touch the window until then, so it has to wake up itself.
        let wake = wait(&harness).ok_or("no window")?;
        assert_eq!(wake == SHOWN_FOR, !stays, "{wake:?}");
        fake::advance(&host, SHOWN_FOR);
        harness.run();
        assert_eq!(harness.query_by_label(&notice.text).is_some(), stays);
    }
    Ok(())
}

#[test]
fn every_kind_of_notice_can_be_dismissed_with_its_cross() {
    let (mut harness, _host) = shown(silent_with_host());
    let now = harness.state().host.now();
    let state = harness.state_mut();
    let warning = Notice::warning("No such file");
    state.notices.post(Topic::Sounds, warning, now);
    state.tell(Notice::info("Saved pattern.json"));
    harness.run();
    let all = [
        (Topic::Action, "Saved pattern.json"),
        (Topic::Output, NO_SOUND),
        (Topic::Sounds, "No such file"),
    ];
    for (index, (topic, text)) in all.into_iter().enumerate() {
        let cross = harness.get_by_label(topic.dismiss_name());
        // At the right of its text, on the same line.
        let (cross, label) = (cross.rect(), harness.get_by_label(text).rect());
        assert!(cross.left() > label.right() && label.y_range().contains(cross.center().y));
        harness.get_by_label(topic.dismiss_name()).click();
        harness.run();
        // It is gone, stays away, and the others are still there.
        harness.run();
        for (other, (_, text)) in all.into_iter().enumerate() {
            assert_eq!(harness.query_by_label(text).is_some(), other > index);
        }
    }
}

#[test]
fn an_export_says_that_it_runs_for_as_long_as_it_does() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = shown(quiet_with_host());
    answer(&host, folder.path().join("groove.mid"));
    let ctx = harness.ctx.clone();
    let now = harness.state().host.now();
    harness
        .state_mut()
        .perform(MenuAction::Export(Export::Midi), &ctx, now);
    fake::advance(&host, SHOWN_FOR * 2);
    harness.run();
    assert!(harness.query_by_label("Exporting…").is_some());
    fake::run_jobs(&host);
    harness.run();
    assert!(harness.query_by_label("Exporting…").is_none());
    assert!(
        harness
            .query_by_label("Exported 15 beats to groove.mid")
            .is_some()
    );
    Ok(())
}

#[test]
fn a_problem_found_at_the_start_stays_when_the_recovery_offer_is_answered() -> TestResult {
    let folder = tempfile::tempdir()?;
    std::fs::write(folder.path().join("instruments.json"), "broken")?;
    syzygy_document::storage::save(&folder.path().join("recovery.json"), &four_tracks())?;
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(folder.path().to_owned());
    let app = DrumApp::new(Box::new(FakeHost(host.clone())));
    let (mut harness, _host) = shown((app, host));
    // The question finds its place in the middle once its size is known.
    harness.run();
    harness.get_by_label("Restore it").click();
    harness.run();
    harness.get_by_label("Restored the pattern that was not saved");
    harness.get_by_label_contains("not a list of instruments");
    harness.get_by_label(Topic::Storage.dismiss_name()).click();
    harness.run();
    assert!(
        harness
            .query_by_label_contains("not a list of instruments")
            .is_none()
    );
    Ok(())
}

#[test]
fn the_result_of_an_export_does_not_hide_what_went_wrong_meanwhile() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut harness, host) = shown(quiet_with_host());
    answer(&host, folder.path().join("groove.mid"));
    harness.get_by_label("Export MIDI…").click();
    harness.run();
    answer(&host, folder.path().join("no folder/groove.json"));
    harness.get_by_label("Save").click();
    harness.run();
    fake::run_jobs(&host);
    harness.run();
    harness.get_by_label("Exported 15 beats to groove.mid");
    harness.get_by_label_contains("Could not save groove.json");
    Ok(())
}

#[test]
fn play_says_again_that_there_is_no_sound_output() {
    let (mut harness, _host) = shown(silent_with_host());
    harness.get_by_label(Topic::Output.dismiss_name()).click();
    harness.run();
    assert!(harness.query_by_label(NO_SOUND).is_none());
    harness.get_by_label("Play").click();
    harness.run();
    assert!(harness.query_by_label(NO_SOUND).is_some());
}
