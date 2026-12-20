//! The window drawn headlessly (no GPU) and operated like a user would: each
//! control is found by its accessible name, changed, and the model checked.

use std::error::Error;
use std::rc::Rc;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy::model::{MAX_CELL_LEN, SoundChoice, StepChoice};
use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use crate::fake::{self, FakeHost};
use crate::theme;

type TestResult = Result<(), Box<dyn Error>>;

/// An app with no sound output and no banner.
pub(super) fn quiet() -> DrumApp {
    let mut app = DrumApp::new(Box::new(FakeHost(fake::host([]))));
    app.audio_error = None;
    app
}

pub(super) fn window(app: DrumApp, width: f32, theme: egui::Theme) -> Harness<'static, DrumApp> {
    let harness = Harness::builder()
        .with_size(egui::vec2(width, 640.0))
        .with_theme(theme)
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app);
    theme::install(&harness.ctx);
    harness
}

fn dark() -> Harness<'static, DrumApp> {
    window(quiet(), 1000.0, egui::Theme::Dark)
}

pub(super) fn row<'a>(
    harness: &'a Harness<'static, DrumApp>,
    index: usize,
) -> Result<&'a syzygy::model::TrackRow, &'static str> {
    harness.state().model.rows.get(index).ok_or("no such row")
}

#[test]
fn the_window_draws_in_both_themes_and_at_every_width() {
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        for width in [420.0, 820.0, 1000.0, 1400.0] {
            let mut harness = window(quiet(), width, theme);
            harness.run();
            // The same controls are there however the top bar wraps.
            harness.get_by_label("Open…");
            harness.get_by_label("Export WAV…");
            harness.get_by_label("Play");
        }
    }
}

#[test]
fn a_long_realignment_text_never_overlaps_the_buttons_or_leaves_the_window() {
    // Odd lengths and own tempos give a long realignment text.
    let mut app = quiet();
    for (index, (len, bpm)) in [(7, 97), (11, 133), (13, 71), (5, 240)]
        .into_iter()
        .enumerate()
    {
        app.model.set_length(index, len);
        app.model.set_own_bpm(index, Some(Tempo::clamped(bpm)));
    }
    for width in [420.0, 820.0, 1000.0] {
        let mut harness = window(app_like(&app), width, egui::Theme::Dark);
        harness.run();
        let text = harness.get_by_label_contains("Realigns every").rect();
        let buttons: Vec<egui::Rect> = ["Open…", "Save as…", "Export MIDI…", "Export WAV…"]
            .into_iter()
            .map(|label| harness.get_by_label(label).rect())
            .collect();
        for button in &buttons {
            assert!(!text.intersects(*button), "text over a button at {width}");
        }
        // The buttons share one row below the text and the Play button.
        let play = harness.get_by_label("Play").rect();
        let first_top = buttons.first().map(egui::Rect::top);
        for button in &buttons {
            assert!(button.top() >= text.bottom() && button.top() >= play.bottom());
            assert!(first_top.is_some_and(|top| (button.top() - top).abs() < 1.0));
        }
        assert!(text.right() <= width, "text outside the window at {width}");
    }
}

/// A fresh app with the same pattern, as the harness takes the app by value.
fn app_like(app: &DrumApp) -> DrumApp {
    let mut copy = quiet();
    copy.model = app.model.clone();
    copy
}

#[test]
fn the_tempo_control_changes_the_tempo() {
    let mut harness = dark();
    harness
        .get_by_label("Tempo in beats per minute")
        .set_value_accesskit(133.0);
    harness.run();
    assert_eq!(harness.state().model.bpm, Tempo::clamped(133));
    assert!(harness.state().tempo_dirty);
}

#[test]
fn the_master_equalizer_sliders_change_the_bands() {
    let mut harness = dark();
    harness
        .get_by_label("Master equalizer low")
        .set_value_accesskit(6.0);
    harness
        .get_by_label("Master equalizer mid")
        .set_value_accesskit(-3.0);
    harness
        .get_by_label("Master equalizer high")
        .set_value_accesskit(12.0);
    harness.run();
    let eq = harness.state().model.master.eq;
    assert_eq!((eq.low, eq.mid, eq.high), (6, -3, 12));
    assert!(harness.state().master_dirty);
    // Reset is only enabled while something is changed, and puts everything back.
    harness.get_by_label("Reset master equalizer").click();
    harness.run();
    assert!(harness.state().model.master.eq.is_flat());
}

#[test]
fn the_master_volume_slider_changes_the_volume() {
    let mut harness = dark();
    harness
        .get_by_label("Master volume")
        .set_value_accesskit(40.0);
    harness.run();
    assert_eq!(harness.state().model.master.volume, 40);
    assert!(harness.state().master_dirty);
    // The slider does not go past its ends.
    harness
        .get_by_label("Master volume")
        .set_value_accesskit(400.0);
    harness.run();
    assert_eq!(harness.state().model.master.volume, 100);
}

#[test]
fn every_track_has_a_volume_slider() -> TestResult {
    let mut harness = dark();
    for track in 1..=4 {
        harness.get_by_label(&format!("Track {track} volume"));
    }
    harness
        .get_by_label("Track 2 volume")
        .set_value_accesskit(35.0);
    harness.run();
    assert_eq!(row(&harness, 1)?.strip.volume, 35);
    // Only that track, and only its strip, is marked.
    assert_eq!(harness.state().strips_dirty, {
        let mut expected = [false; MAX_TRACKS];
        if let Some(flag) = expected.get_mut(1) {
            *flag = true;
        }
        expected
    });
    assert_eq!(row(&harness, 0)?.strip.volume, 100);
    Ok(())
}

#[test]
fn a_tracks_equalizer_is_folded_away_until_it_is_opened() -> TestResult {
    let mut harness = dark();
    assert!(harness.query_by_label("Track 1 equalizer low").is_none());
    harness.get_by_label("Track 1 equalizer").click();
    harness.run();
    // Open for that track only.
    harness.get_by_label("Track 1 equalizer low");
    assert!(harness.query_by_label("Track 2 equalizer low").is_none());

    harness
        .get_by_label("Track 1 equalizer low")
        .set_value_accesskit(-6.0);
    harness
        .get_by_label("Track 1 equalizer mid")
        .set_value_accesskit(3.0);
    harness
        .get_by_label("Track 1 equalizer high")
        .set_value_accesskit(9.0);
    harness.run();
    let eq = row(&harness, 0)?.strip.eq;
    assert_eq!((eq.low, eq.mid, eq.high), (-6, 3, 9));
    assert!(
        harness
            .state()
            .strips_dirty
            .first()
            .copied()
            .unwrap_or(false)
    );
    assert!(row(&harness, 1)?.strip.eq.is_flat());

    harness.get_by_label("Reset track 1 equalizer").click();
    harness.run();
    assert!(row(&harness, 0)?.strip.eq.is_flat());

    // Closing it again hides the sliders but keeps the setting.
    harness
        .get_by_label("Track 1 equalizer low")
        .set_value_accesskit(2.0);
    harness.run();
    harness.get_by_label("Track 1 equalizer").click();
    harness.run();
    assert!(harness.query_by_label("Track 1 equalizer low").is_none());
    assert_eq!(row(&harness, 0)?.strip.eq.low, 2);
    Ok(())
}

#[test]
fn the_instrument_drop_down_changes_the_instrument() -> TestResult {
    let mut harness = dark();
    harness.get_by_label("Track 1 instrument").click();
    harness.run();
    harness.get_by_label("Ride").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.instrument, Instrument::Ride);
    Ok(())
}

#[test]
fn the_step_drop_down_offers_presets_and_tuplets() -> TestResult {
    let mut harness = dark();
    harness.get_by_label("Track 1 step duration").click();
    harness.run();
    harness.get_by_label("1/8 triplet").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.step, StepChoice::EighthTriplet);

    // Choosing "Tuplet" starts from a default and shows its two numbers.
    harness.get_by_label("Track 1 step duration").click();
    harness.run();
    harness.get_by_label("Tuplet").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.step, StepChoice::DEFAULT_TUPLET);
    harness
        .get_by_label("Track 1 tuplet strokes")
        .set_value_accesskit(7.0);
    harness
        .get_by_label("Track 1 tuplet beats")
        .set_value_accesskit(3.0);
    harness.run();
    assert_eq!(
        row(&harness, 0)?.step,
        StepChoice::Tuplet {
            strokes: 7,
            beats: 3
        }
    );

    // Choosing "Tuplet" again keeps the numbers the user set.
    harness.get_by_label("Track 1 step duration").click();
    harness.run();
    harness.get_by_label("Tuplet").click();
    harness.run();
    assert_eq!(
        row(&harness, 0)?.step,
        StepChoice::Tuplet {
            strokes: 7,
            beats: 3
        }
    );
    Ok(())
}

#[test]
fn a_custom_sound_is_listed_as_chosen_and_can_be_replaced() -> TestResult {
    let mut app = quiet();
    app.model
        .set_sound(0, SoundChoice::Custom("/music/snap.wav".into()));
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 1 sound").click();
    harness.run();
    // The file is shown in the list, and clicking it changes nothing.
    assert!(harness.get_all_by_label("snap.wav").count() >= 1);
    harness.get_by_label("Punchy").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.sound, SoundChoice::Builtin(1));
    Ok(())
}

#[test]
fn the_length_buttons_resize_the_cell_and_stop_at_both_limits() {
    let mut harness = dark();
    let steps = |harness: &Harness<'static, DrumApp>| {
        harness
            .state()
            .model
            .rows
            .first()
            .map(|row| row.cell.len().get())
    };
    assert_eq!(steps(&harness), Some(4));
    harness
        .get_by_label("Track 1 longer cell")
        .click_accesskit();
    harness.run();
    assert_eq!(steps(&harness), Some(5));
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness.run();
    assert_eq!(steps(&harness), Some(3));

    // At one step the minus does nothing; at the longest cell the plus does nothing.
    harness.state_mut().model.set_length(0, 1);
    harness.run();
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness.run();
    assert_eq!(steps(&harness), Some(1));
    harness.state_mut().model.set_length(0, MAX_CELL_LEN);
    harness.run();
    harness
        .get_by_label("Track 1 longer cell")
        .click_accesskit();
    harness.run();
    assert_eq!(steps(&harness), Some(MAX_CELL_LEN));
}

#[test]
fn typing_notation_changes_the_cell_and_shows_mistakes() -> TestResult {
    let mut harness = dark();
    harness
        .get_by_label("Track 1 notation")
        .set_text_value_accesskit("Xx.g");
    harness.run();
    assert_eq!(row(&harness, 0)?.notation, "Xx.g");
    assert!(row(&harness, 0)?.notation_error.is_none());

    harness
        .get_by_label("Track 1 notation")
        .set_text_value_accesskit("Xx?");
    harness.run();
    let error = row(&harness, 0)?
        .notation_error
        .clone()
        .ok_or("no error shown")?;
    harness.get_by_label(&error);
    // The music keeps the last good cell.
    assert_eq!(row(&harness, 0)?.cell.len().get(), 4);
    Ok(())
}

#[test]
fn the_remove_button_removes_its_track() {
    let mut harness = dark();
    harness.get_by_label("Remove track 2").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), 3);
    assert!(harness.state().arrangement_dirty);
    assert!(harness.query_by_label("Track 4 notation").is_none());
}

#[test]
fn own_tempo_has_its_own_number() -> TestResult {
    let mut harness = dark();
    harness.get_by_label("Track 1 own tempo").click();
    harness.run();
    harness
        .get_by_label("Track 1 own tempo BPM")
        .set_value_accesskit(133.0);
    harness.run();
    assert_eq!(row(&harness, 0)?.own_bpm, Some(Tempo::clamped(133)));
    // Unchecking goes back to the master tempo.
    harness.get_by_label("Track 1 own tempo").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.own_bpm, None);
    Ok(())
}

#[test]
fn add_track_stops_at_the_track_limit() {
    let mut harness = dark();
    for _ in 0..MAX_TRACKS {
        // Rows pile up below the window, so the button is pressed without the mouse.
        harness.get_by_label("Add track").click_accesskit();
        harness.run();
    }
    assert_eq!(harness.state().model.rows.len(), MAX_TRACKS);
    // The button is still there but does nothing any more.
    harness.get_by_label("Add track").click_accesskit();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), MAX_TRACKS);
}

#[test]
fn the_playhead_is_drawn_for_every_kind_of_row() {
    // A playing fake, with a tuplet row, a row with its own tempo and a ghost note.
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let mut app = DrumApp::new(Box::new(FakeHost(host)));
    if let Some(row) = app.model.rows.get_mut(1) {
        row.step = StepChoice::DEFAULT_TUPLET;
    }
    app.model.set_own_bpm(2, Some(Tempo::clamped(133)));
    app.model.set_notation(0, "Xxg.");
    for theme in [egui::Theme::Dark, egui::Theme::Light] {
        let mut harness = window(
            DrumApp::new(Box::new(FakeHost(fake::host([Ok(Rc::clone(&output))])))),
            1000.0,
            theme,
        );
        {
            let mut state = output.borrow_mut();
            state.playing = true;
            state.position = 1.3;
        }
        harness.state_mut().model = app.model.clone();
        harness.state_mut().arrangement_dirty = true;
        harness.step();
        harness.step();
        harness.get_by_label("Stop");
        harness.get_by_label("Track 1 step 3: ghost");
    }
}

#[test]
fn eframe_can_run_the_window() {
    let mut harness = Harness::new_eframe(|_| quiet());
    harness.run();
    harness.get_by_label("Play");
}

#[test]
fn the_tools_of_every_row_line_up_however_the_controls_wrap() {
    for width in [820.0, 1000.0] {
        // A tuplet row has the most controls, so it wraps first.
        let mut app = quiet();
        if let Some(row) = app.model.rows.get_mut(1) {
            row.step = StepChoice::DEFAULT_TUPLET;
        }
        // Shorter numbers beside the volume sliders must not move what is after them.
        for (index, volume) in [(2, 60), (3, 5)] {
            if let Some(row) = app.model.rows.get_mut(index) {
                row.strip.volume = volume;
            }
        }
        let mut harness = window(app, width, egui::Theme::Dark);
        harness.run();
        let lefts = |track: usize| -> Vec<f32> {
            [
                format!("Track {track} volume"),
                format!("Track {track} mute"),
                format!("Track {track} solo"),
                format!("Track {track} equalizer"),
                format!("Remove track {track}"),
            ]
            .iter()
            .map(|label| harness.get_by_label(label).rect().left())
            .collect()
        };
        let first = lefts(1);
        for track in 2..=4 {
            for (left, expected) in lefts(track).iter().zip(&first) {
                assert!(
                    (left - expected).abs() < 0.5,
                    "track {track} at {width}: {left} instead of {expected}"
                );
            }
        }
        // The tools are in the order they are drawn and inside the window.
        assert!(first.windows(2).all(|pair| pair[0] < pair[1]));
        let remove = harness.get_by_label("Remove track 1").rect();
        assert!(remove.right() <= width - 16.0);
        if width < 900.0 {
            // This is the case the test is about: the tuplet row wraps.
            let picker = harness.get_by_label("Track 2 instrument").rect();
            let notation = harness.get_by_label("Track 2 notation").rect();
            assert!(notation.top() > picker.bottom(), "the row did not wrap");
        }
    }
}
