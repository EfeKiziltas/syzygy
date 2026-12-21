//! The window drawn headlessly (no GPU) and operated like a user would: each
//! control is found by its accessible name, changed, and the model checked.

use std::error::Error;
use std::rc::Rc;
use std::time::Duration;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy::model::{Glide, MAX_CELL_LEN, OverviewState, SoundChoice, StepChoice, glide_tolerance};
use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use crate::fake::{self, FakeHost};
use crate::menu::MenuAction;
use crate::theme;

type TestResult = Result<(), Box<dyn Error>>;

/// A snare in "3 over 4" against a kick in quarters: 28 beats, whose last
/// snare step runs across the end of a line at some widths. (Pattern file of an outside review.)
pub(super) const THREE_OVER_FOUR: &str = r#"{"version":1,"bpm":100,"eq":{"low":0,"mid":0,"high":0},"volume":100,"tracks":[{"instrument":"snare","cell":"Xxx","step":{"tuplet":{"strokes":3,"beats":4}},"own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"kick","cell":"Xxxxxxx","step":"quarter","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}}]}"#;

/// A snare in "3 over 4", a kick in quarters and a hi-hat in eighths. (Pattern file of an outside review.)
pub(super) const COMBINED: &str = r#"{"version":1,"bpm":72,"eq":{"low":0,"mid":0,"high":0},"volume":100,"tracks":[{"instrument":"snare","cell":"Xxx","step":{"tuplet":{"strokes":3,"beats":4}},"own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"kick","cell":"Xxxx","step":"quarter","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"hi_hat","cell":"Xxx","step":"eighth","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}}]}"#;

/// The model of the pattern file whose content is `json`, loaded as a file is.
pub(super) fn model_from(json: &str) -> Result<syzygy::model::Model, Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("pattern.json");
    std::fs::write(&path, json)?;
    Ok(crate::storage::load(&path)?)
}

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

// ---- the overview ----------------------------------------------------------

/// A straight line the window painted.
struct Painted {
    from: egui::Pos2,
    to: egui::Pos2,
    width: f32,
    colour: egui::Color32,
}

/// A rectangle the window painted, filled and outlined as it was asked to be.
struct Boxed {
    rect: egui::Rect,
    corners: egui::CornerRadius,
    fill: egui::Color32,
    stroke: egui::Stroke,
}

fn collect(shape: &egui::Shape, lines: &mut Vec<Painted>, boxes: &mut Vec<Boxed>) {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, lines, boxes)),
        egui::Shape::LineSegment { points, stroke } => {
            let [from, to] = *points;
            lines.push(Painted {
                from,
                to,
                width: stroke.width,
                colour: stroke.color,
            });
        }
        egui::Shape::Rect(rect) => boxes.push(Boxed {
            rect: rect.rect,
            corners: rect.corner_radius,
            fill: rect.fill,
            stroke: rect.stroke,
        }),
        _ => {}
    }
}

/// Every straight line and every rectangle of the last frame.
fn painted(harness: &Harness<'static, DrumApp>) -> (Vec<Painted>, Vec<Boxed>) {
    let (mut lines, mut boxes) = (Vec::new(), Vec::new());
    for clipped in &harness.output().shapes {
        collect(&clipped.shape, &mut lines, &mut boxes);
    }
    (lines, boxes)
}

/// Every text of the last frame.
pub(super) fn texts(harness: &Harness<'static, DrumApp>) -> Vec<String> {
    fn collect_text(shape: &egui::Shape, found: &mut Vec<String>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect_text(shape, found)),
            egui::Shape::Text(text) => found.push(text.galley.text().to_owned()),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for clipped in &harness.output().shapes {
        collect_text(&clipped.shape, &mut found);
    }
    found
}

/// The lines of one width and colour.
fn lines_of(
    harness: &Harness<'static, DrumApp>,
    width: f32,
    colour: egui::Color32,
) -> Vec<Painted> {
    painted(harness)
        .0
        .into_iter()
        .filter(|line| line.width.to_bits() == width.to_bits() && line.colour == colour)
        .collect()
}

/// A window tall enough to show the whole overview.
pub(super) fn tall(app: DrumApp) -> Harness<'static, DrumApp> {
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.set_size(egui::vec2(1000.0, 1600.0));
    harness.run();
    harness
}

/// The soft bands behind the meetings, as painted.
fn meeting_marks(harness: &Harness<'static, DrumApp>) -> Vec<egui::Rect> {
    let band = theme::meeting_band(egui::Theme::Dark);
    painted(harness)
        .1
        .into_iter()
        .filter(|painted| painted.fill == band)
        .map(|painted| painted.rect)
        .collect()
}

/// The rings round the boxes that take part in a meeting, as painted.
fn meeting_rings(harness: &Harness<'static, DrumApp>) -> Vec<egui::Rect> {
    let colour = theme::meeting_mark(egui::Theme::Dark);
    painted(harness)
        .1
        .into_iter()
        .filter(|painted| {
            painted.stroke.color == colour && painted.stroke.width.to_bits() == 1.5_f32.to_bits()
        })
        .map(|painted| painted.rect)
        .collect()
}

/// The x of every beat line, in the order painted, and so the first is the start of the first line.
fn beat_xs(harness: &Harness<'static, DrumApp>) -> Vec<f32> {
    lines_of(
        harness,
        1.0,
        theme::palette(egui::Theme::Dark)
            .text_muted
            .gamma_multiply(0.3),
    )
    .into_iter()
    .filter(|line| line.from.x.to_bits() == line.to.x.to_bits())
    .map(|line| line.from.x)
    .collect()
}

#[test]
fn the_overview_says_in_words_what_it_shows() {
    let mut harness = dark();
    harness.run();
    harness.get_by_label("Overview: 30 beats, 4 tracks, limbs meet 44 times");
}

#[test]
fn the_overview_draws_every_meeting_once_and_follows_the_pattern() -> TestResult {
    let mut harness = tall(quiet());
    assert_eq!(meeting_marks(&harness).len(), 44);
    // Editing a track changes the picture, in the frame after the edit and with no further input.
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    let state = OverviewState::of(&harness.state().model);
    assert_eq!(*harness.state().overview.state(), state);
    let meetings = state.overview().ok_or("no overview")?.meetings().len();
    assert_ne!(meetings, 44);
    assert_eq!(meeting_marks(&harness).len(), meetings);
    harness.get_by_label(&state.summary());
    Ok(())
}

#[test]
fn a_meeting_is_drawn_at_the_start_and_the_cycle_ends_the_last_line() -> TestResult {
    let harness = tall(quiet());
    // 30 beats over two lines: one cycle-end mark, in the accent colour and twice as thick as a beat line.
    let ends = lines_of(&harness, 2.0, theme::palette(egui::Theme::Dark).accent);
    assert_eq!(ends.len(), 1);
    // Beat lines are painted for each of the 30 beats.
    let beats = beat_xs(&harness);
    assert_eq!(beats.len(), 30);
    // The first meeting is at the start of a line, the same x as the first beat
    // line (its band reaches 3 units to the left of the boxes).
    let first = meeting_marks(&harness)
        .into_iter()
        .next()
        .ok_or("no meeting")?;
    let beat = beats.first().ok_or("no beat line")?;
    assert!((first.left() + 3.0 - beat).abs() < 0.01);
    Ok(())
}

#[test]
fn a_meeting_rings_the_boxes_that_take_part_and_the_restart_is_only_a_tick() {
    let harness = tall(quiet());
    let bands = meeting_marks(&harness);
    let rings = meeting_rings(&harness);
    // Two or more rings in every meeting, and they sit inside the band's top and bottom.
    assert!(rings.len() >= 2 * bands.len());
    for ring in &rings {
        assert!(
            bands
                .iter()
                .any(|band| band.top() <= ring.top() && ring.bottom() <= band.bottom())
        );
    }
    // A tick is short: no taller than the gap between two lanes and a few units into its lane.
    let tick = theme::restart_mark(egui::Theme::Dark);
    let ticks = lines_of(&harness, 1.5, tick);
    assert!(!ticks.is_empty());
    assert!(ticks.iter().all(|tick| (tick.to.y - tick.from.y) < 10.0));
}

#[test]
fn the_playhead_moves_across_the_overview_and_is_not_there_when_stopped() -> TestResult {
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let mut harness = tall(DrumApp::new(Box::new(FakeHost(host))));
    let playhead = theme::playhead_ring(egui::Theme::Dark);
    let head =
        |harness: &Harness<'static, DrumApp>| lines_of(harness, playhead.width, playhead.color);
    assert!(head(&harness).is_empty());
    {
        let mut state = output.borrow_mut();
        state.playing = true;
        state.position = 2.5;
    }
    harness.step();
    harness.step();
    // The first beat line is at beat 0.
    let xs = beat_xs(&harness);
    let start = *xs.first().ok_or("no beat line")?;
    let beat = xs.get(1).ok_or("no second beat line")? - start;
    let first = head(&harness);
    let first = first.first().ok_or("no playhead")?;
    assert!((first.from.x - (start + 2.5 * beat)).abs() < 0.01);
    output.borrow_mut().position = 4.0;
    harness.step();
    harness.step();
    let second = head(&harness);
    let second = second.first().ok_or("no playhead")?;
    assert!((second.from.x - (start + 4.0 * beat)).abs() < 0.01);
    // Past the end of the first line it is on the second line, further down.
    output.borrow_mut().position = 25.5;
    harness.step();
    harness.step();
    let later = head(&harness);
    assert_eq!(later.len(), 1);
    assert!(later.first().ok_or("no playhead")?.from.y > first.to.y);
    output.borrow_mut().playing = false;
    harness.step();
    assert!(head(&harness).is_empty());
    Ok(())
}

/// An app on a fake output that plays at `position` and publishes every `buffer`, with its host.
fn playing_at(
    position: f64,
    buffer: Duration,
) -> (DrumApp, crate::fake::SharedOutput, crate::fake::SharedHost) {
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
    {
        let mut state = output.borrow_mut();
        state.playing = true;
        state.position = position;
        state.buffer = Some(buffer);
    }
    (app, output, host)
}

#[test]
fn the_window_draws_often_enough_for_the_overview_line_only_while_it_is_in_view() -> TestResult {
    let (app, _output, _host) = playing_at(2.5, Duration::from_millis(5));
    let mut harness = tall(app);
    harness.step();
    // The line is in view and fast: the glide's wait, not the 150 ms of the next step.
    assert_eq!(repaint_delay(&harness), Some(super::GLIDE_MIN_WAIT));
    // In a window too short to reach the overview, the line is not drawn, so
    // only the steps and the readout set the pace.
    harness.set_size(egui::vec2(1000.0, 200.0));
    // A frame after a resize asks for the next at once, to lay out again.
    harness.run_steps(4);
    let wait = repaint_delay(&harness).ok_or("no delay")?;
    assert!(wait > super::GLIDE_MIN_WAIT, "{wait:?}");
    Ok(())
}

#[test]
fn the_overview_line_runs_on_the_clock_while_the_published_position_stands_still() -> TestResult {
    let (app, _output, host) = playing_at(2.0, Duration::from_millis(46));
    let mut harness = tall(app);
    let playhead = theme::playhead_ring(egui::Theme::Dark);
    let line_x = |harness: &Harness<'static, DrumApp>| -> Result<f32, &'static str> {
        lines_of(harness, playhead.width, playhead.color)
            .first()
            .map(|line| line.from.x)
            .ok_or("no playhead")
    };
    harness.step();
    let xs = beat_xs(&harness);
    let beat = xs.get(1).ok_or("no second beat line")? - xs.first().ok_or("no beat line")?;
    let before = line_x(&harness)?;
    // 20 ms later and nothing new published: at 100 bpm the line has gone on by a thirtieth of a beat.
    fake::advance(&host, Duration::from_millis(20));
    harness.step();
    let moved = line_x(&harness)? - before;
    let expected = beat * 0.02 * 100.0 / 60.0;
    assert!(
        (moved - expected).abs() < 0.1,
        "{moved} instead of {expected}"
    );
    Ok(())
}

#[test]
fn the_glide_is_given_the_tolerance_of_the_audio_buffer() {
    let buffer = Duration::from_millis(46);
    let (app, output, host) = playing_at(2.0, buffer);
    let mut harness = tall(app);
    let first = host.borrow().clock;
    harness.step();
    // 41.667 ms later the audio thread publishes a position 60 ms of music
    // ahead of where the line is: inside two buffers, outside the slack alone.
    let step = Duration::from_micros(41_667);
    fake::advance(&host, step);
    output.borrow_mut().position = 2.0 + 0.060 * 100.0 / 60.0 + step.as_secs_f64() * 100.0 / 60.0;
    let published = output.borrow().position;
    harness.step();
    let follow = |buffer: Duration| {
        let tolerance = glide_tolerance(buffer);
        let mut glide = Glide::new();
        glide.follow(2.0, first, Tempo::clamped(100), tolerance);
        glide.follow(published, first + step, Tempo::clamped(100), tolerance);
        glide
    };
    assert_eq!(harness.state().glide, follow(buffer));
    // The same frames with no buffer known would have snapped to the published position.
    assert_ne!(follow(buffer), follow(Duration::ZERO));
}

#[test]
fn a_track_that_is_not_heard_is_drawn_dimmed_in_the_overview() -> TestResult {
    let dimmed = |harness: &Harness<'static, DrumApp>| {
        let look = theme::step_look(
            egui::Theme::Dark,
            Instrument::Kick,
            syzygy_engine::Step::Accent,
        );
        let faded = look
            .fill
            .gamma_multiply(syzygy_export::look::INAUDIBLE_STRENGTH);
        painted(harness)
            .1
            .iter()
            .filter(|painted| painted.fill == faded)
            .count()
    };
    let heard = tall(quiet());
    assert_eq!(dimmed(&heard), 0);
    let mut app = quiet();
    app.model.rows.first_mut().ok_or("no row")?.muted = true;
    let muted = tall(app);
    // Every accent of the kick lane (one in each pass of its cell) is dimmed.
    assert_eq!(dimmed(&muted), 30);
    // The meetings are still drawn: they belong to the pattern, not to what is heard.
    assert_eq!(meeting_marks(&muted).len(), 44);
    Ok(())
}

#[test]
fn a_track_with_its_own_tempo_hides_the_overview_and_the_export_says_why() {
    let mut app = quiet();
    app.model.set_own_bpm(1, Some(Tempo::clamped(133)));
    let harness = tall(app);
    harness.get_by_label_contains("Overview hidden: a track has its own tempo");
    assert_eq!(meeting_marks(&harness).len(), 0);
    assert!(
        harness
            .get_by_label("Export overview…")
            .accesskit_node()
            .is_disabled()
    );
}

#[test]
fn a_pattern_that_takes_too_long_hides_the_overview_and_says_why() {
    let mut app = quiet();
    for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
        app.model.set_length(row, length);
    }
    let harness = tall(app);
    harness.get_by_label_contains("Overview hidden: the pattern takes too many steps or beats");
    assert_eq!(meeting_marks(&harness).len(), 0);
}

#[test]
fn with_no_track_the_overview_asks_for_one() {
    let mut app = quiet();
    while !app.model.rows.is_empty() {
        app.model.remove_row(0);
    }
    let harness = tall(app);
    harness.get_by_label("Overview: add a track to see it");
}

#[test]
fn the_overview_can_be_folded_away_and_stays_folded_through_edits() {
    let mut harness = tall(quiet());
    assert_eq!(meeting_marks(&harness).len(), 44);
    harness.get_by_label_contains("Overview: 30 beats").click();
    harness.run();
    assert_eq!(meeting_marks(&harness).len(), 0);
    // An edit changes the words of the heading, but not whether it is open.
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    assert_eq!(meeting_marks(&harness).len(), 0);
    harness.get_by_label_contains("Overview: ").click();
    harness.run();
    assert_ne!(meeting_marks(&harness).len(), 0);
}

/// How long the window said it can wait before the next frame, after the last one.
fn repaint_delay(harness: &Harness<'static, DrumApp>) -> Option<std::time::Duration> {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.repaint_delay)
}

#[test]
fn a_window_standing_still_asks_for_no_more_frames() {
    // With a sound output: without one the window looks for it once a second.
    let host = fake::host([Ok(fake::output())]);
    let mut harness = tall(DrumApp::new(Box::new(FakeHost(host))));
    // `run` gave up on nothing: no frame asked for another. Any further frame
    // changes nothing and asks for nothing either.
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::MAX));
    // After an edit, one more frame is asked for, and then none.
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    harness.run();
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::MAX));
}

#[test]
fn undoing_draws_the_overview_of_the_pattern_it_went_back_to() -> TestResult {
    let (sender, receiver) = std::sync::mpsc::channel();
    let host = fake::host([Ok(fake::output())]);
    let app = DrumApp::new(Box::new(FakeHost(host))).with_menu_events(receiver);
    let mut harness = tall(app);
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    assert_ne!(meeting_marks(&harness).len(), 44);
    sender.send(MenuAction::Undo)?;
    harness.step();
    // The overview of this frame was drawn before the undo took the edit
    // back, so another frame is asked for, and that one has the old meetings.
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    harness.run();
    assert_eq!(meeting_marks(&harness).len(), 44);
    harness.step();
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::MAX));
    Ok(())
}

#[test]
fn every_lane_is_painted_in_the_colour_of_its_own_instrument() -> TestResult {
    let harness = tall(quiet());
    let state = OverviewState::of(&harness.state().model);
    let overview = state.overview().ok_or("no overview")?;
    let boxes = painted(&harness).1;
    let mut fills = Vec::new();
    for (index, lane) in overview.lanes().iter().enumerate() {
        let fill = theme::step_look(
            egui::Theme::Dark,
            lane.instrument,
            syzygy_engine::Step::Accent,
        )
        .fill;
        let accents = lane
            .steps
            .iter()
            .filter(|step| step.kind == syzygy_engine::Step::Accent)
            .count();
        assert!(accents > 0, "lane {index} has no accent");
        // Each accent is drawn once in the colour of the lane's own instrument.
        let painted_in_it = boxes.iter().filter(|boxed| boxed.fill == fill).count();
        assert!(
            painted_in_it >= accents,
            "lane {index}: {painted_in_it} of {accents}"
        );
        fills.push(fill);
    }
    // The four instruments really have four colours, or the check above proves nothing.
    let distinct: std::collections::BTreeSet<[u8; 4]> =
        fills.iter().map(egui::Color32::to_array).collect();
    assert_eq!(distinct.len(), overview.lanes().len());
    Ok(())
}

#[test]
fn the_lanes_are_named_and_the_beats_counted_in_the_picture() {
    let harness = tall(quiet());
    let words = texts(&harness);
    // 30 beats on two lines: each lane's name is at the left of both.
    for name in ["1 Kick", "2 Snare", "3 Hi-hat", "4 Ride bell"] {
        assert_eq!(
            words.iter().filter(|word| *word == name).count(),
            2,
            "{name}"
        );
    }
    for beat in ["1", "30"] {
        assert!(words.iter().any(|word| word == beat), "beat {beat}");
    }
}

/// A window `width` wide and tall enough to show the whole overview.
fn tall_at(app: DrumApp, width: f32) -> Harness<'static, DrumApp> {
    let mut harness = window(app, width, egui::Theme::Dark);
    harness.set_size(egui::vec2(width, 2400.0));
    harness.run();
    harness
}

/// The app with the pattern file whose content is `json`.
fn app_with(json: &str) -> Result<DrumApp, Box<dyn Error>> {
    let mut app = quiet();
    app.model = model_from(json)?;
    Ok(app)
}

/// The boxes painted in the dark theme in the colour `instrument` gives a
/// stroke or an accent, `strength` as strong, with the height of `tall` boxes or not.
fn boxes_of(
    harness: &Harness<'static, DrumApp>,
    instrument: Instrument,
    strength: f32,
    tall: bool,
) -> Vec<egui::Rect> {
    let fills: Vec<egui::Color32> = [syzygy_engine::Step::Accent, syzygy_engine::Step::Stroke]
        .into_iter()
        .map(|kind| {
            theme::step_look(egui::Theme::Dark, instrument, kind)
                .fill
                .gamma_multiply(strength)
        })
        .collect();
    // Only what is below the heading of the overview, not the tiles of the rows above it.
    let below = harness.get_by_label_contains("Overview: ").rect().bottom();
    painted(harness)
        .1
        .into_iter()
        .filter(|boxed| boxed.rect.top() > below)
        .filter(|boxed| fills.contains(&boxed.fill) && (boxed.rect.height() > 15.0) == tall)
        .map(|boxed| boxed.rect)
        .collect()
}

#[test]
fn a_step_cut_at_the_end_of_a_line_is_one_attack_and_a_tail_in_the_panel() -> TestResult {
    let tail = syzygy_export::look::TAIL_STRENGTH;
    for width in [1000.0, 700.0] {
        let harness = tall_at(app_with(THREE_OVER_FOUR)?, width);
        // 21 snare attacks, however the lines cut the steps, and 28 of the kick.
        assert_eq!(boxes_of(&harness, Instrument::Snare, 1.0, true).len(), 21);
        assert_eq!(boxes_of(&harness, Instrument::Kick, 1.0, true).len(), 28);
        // A step is cut: its rest is a bar, thinner than any box, in a fainter colour.
        let tails = boxes_of(&harness, Instrument::Snare, tail, false);
        assert!(!tails.is_empty(), "{width}");
        assert!(tails.iter().all(|bar| bar.height() < 10.0));
        // Each cut step ran on to the edge: a box with a square right side, rounded at the left.
        let snare_fills = [syzygy_engine::Step::Accent, syzygy_engine::Step::Stroke]
            .map(|kind| theme::step_look(egui::Theme::Dark, Instrument::Snare, kind).fill);
        let running = painted(&harness)
            .1
            .iter()
            .filter(|boxed| snare_fills.contains(&boxed.fill) && boxed.rect.height() > 15.0)
            .filter(|boxed| boxed.corners.ne == 0 && boxed.corners.nw > 0)
            .count();
        // (The tiles of the track row above are square-cornered at neither side.)
        assert_eq!(running, tails.len(), "{width}");
        // The seven meetings are those of the pattern; none is drawn on a tail.
        assert_eq!(meeting_marks(&harness).len(), 7);
        for bar in &tails {
            assert!(
                !meeting_rings(&harness)
                    .iter()
                    .any(|ring| ring.contains_rect(*bar))
            );
        }
        // In the last beat only the kick has an attack: the snare's last step began before it.
        let muted = theme::palette(egui::Theme::Dark)
            .text_muted
            .gamma_multiply(0.3);
        let beat_lines = lines_of(&harness, 1.0, muted);
        let last_beat = beat_lines.last().ok_or("no beat line")?;
        let late = |instrument| {
            boxes_of(&harness, instrument, 1.0, true)
                .iter()
                .filter(|boxed| {
                    boxed.left() >= last_beat.from.x - 0.5 && boxed.top() > last_beat.from.y
                })
                .count()
        };
        assert_eq!((late(Instrument::Snare), late(Instrument::Kick)), (0, 1));
    }
    // Wide enough for one line, nothing is cut and the count is the same.
    let harness = tall_at(app_with(THREE_OVER_FOUR)?, 1500.0);
    assert_eq!(boxes_of(&harness, Instrument::Snare, 1.0, true).len(), 21);
    assert_eq!(boxes_of(&harness, Instrument::Snare, tail, false), []);
    Ok(())
}

/// Which of the three lanes of `COMBINED` are drawn dimmed in the panel.
fn dimmed_lanes(harness: &Harness<'static, DrumApp>) -> Vec<usize> {
    let strength = syzygy_export::look::INAUDIBLE_STRENGTH;
    [Instrument::Snare, Instrument::Kick, Instrument::HiHat]
        .into_iter()
        .enumerate()
        .filter(|(_, instrument)| !boxes_of(harness, *instrument, strength, true).is_empty())
        .map(|(lane, _)| lane)
        .collect()
}

#[test]
fn the_panel_dims_the_lanes_that_are_not_heard_and_their_rings_too() -> TestResult {
    let mut muted = app_with(COMBINED)?;
    muted.model.rows.first_mut().ok_or("no row")?.muted = true;
    let mut soloed = app_with(COMBINED)?;
    soloed.model.rows.get_mut(1).ok_or("no row")?.solo = true;
    let ring_colours = |harness: &Harness<'static, DrumApp>| {
        let full = theme::meeting_mark(egui::Theme::Dark);
        let dim = full.gamma_multiply(syzygy_export::look::INAUDIBLE_STRENGTH);
        let all = painted(harness).1;
        let count = |colour| {
            all.iter()
                .filter(|boxed| {
                    boxed.stroke.color == colour && (boxed.stroke.width - 1.5).abs() < 0.01
                })
                .count()
        };
        (count(full), count(dim))
    };
    let everything = tall(app_with(COMBINED)?);
    assert_eq!(dimmed_lanes(&everything), Vec::<usize>::new());
    let (full, dim) = ring_colours(&everything);
    assert!(full > 0);
    assert_eq!(dim, 0);
    let muted = tall(muted);
    assert_eq!(dimmed_lanes(&muted), vec![0]);
    let soloed = tall(soloed);
    assert_eq!(dimmed_lanes(&soloed), vec![0, 2]);
    // With only the kick heard, the rings of the other two lanes are dimmed and its own are not.
    let (full_solo, dim_solo) = ring_colours(&soloed);
    let state = OverviewState::of(&soloed.state().model);
    let overview = state.overview().ok_or("no overview")?;
    let kick_rings: usize = overview
        .meetings()
        .iter()
        .filter(|meeting| meeting.lanes.contains(&1))
        .count();
    assert_eq!(full_solo, kick_rings);
    assert_eq!(full_solo + dim_solo, full);
    // The bands do not change.
    assert_eq!(
        meeting_marks(&soloed).len(),
        meeting_marks(&everything).len()
    );
    Ok(())
}
