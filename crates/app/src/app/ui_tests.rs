//! The window drawn headlessly (no GPU) and operated like a user would: each
//! control is found by its accessible name, changed, and the model checked.

use std::error::Error;
use std::rc::Rc;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::{MAX_TRACKS, Transport};
use syzygy_document::model::{MAX_CELL_LEN, OverviewState, SoundChoice, StepChoice};
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use super::test_support::{
    delayed_click, is_off, quiet, quiet_for, with_menu, with_model, with_sound, with_sound_for,
};
use crate::fake::{self, Call, SharedOutput};
use crate::host::FileRequest;
use crate::menu::{Export, MenuAction};
use crate::theme;
use syzygy_document::fixtures::{four_tracks, sixteenths};
use syzygy_document::volume::Volume;

type TestResult = Result<(), Box<dyn Error>>;

/// A snare in "3 over 4" against a kick in quarters: 28 beats, whose last
/// snare step runs across the end of a line at some widths. (Pattern file of an outside review.)
pub(super) const THREE_OVER_FOUR: &str = r#"{"version":1,"bpm":100,"eq":{"low":0,"mid":0,"high":0},"volume":100,"tracks":[{"instrument":"snare","cell":"Xxx","step":{"tuplet":{"strokes":3,"beats":4}},"own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"kick","cell":"Xxxxxxx","step":"quarter","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}}]}"#;

/// A snare in "3 over 4", a kick in quarters and a hi-hat in eighths. (Pattern file of an outside review.)
pub(super) const COMBINED: &str = r#"{"version":1,"bpm":72,"eq":{"low":0,"mid":0,"high":0},"volume":100,"tracks":[{"instrument":"snare","cell":"Xxx","step":{"tuplet":{"strokes":3,"beats":4}},"own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"kick","cell":"Xxxx","step":"quarter","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}},{"instrument":"hi_hat","cell":"Xxx","step":"eighth","own_bpm":null,"sound":{"builtin":0},"volume":100,"eq":{"low":0,"mid":0,"high":0}}]}"#;

/// The model of the pattern file whose content is `json`, loaded as a file is.
pub(super) fn model_from(json: &str) -> Result<syzygy_document::model::Model, Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("pattern.json");
    std::fs::write(&path, json)?;
    Ok(syzygy_document::storage::load(&path)?)
}

pub(super) fn window(app: DrumApp, width: f32, theme: egui::Theme) -> Harness<'static, DrumApp> {
    // The first click uses coordinates from the very first layout.
    Harness::builder()
        .with_size(egui::vec2(width, 640.0))
        .with_theme(theme)
        .with_context_setup(theme::install)
        .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app)
}

/// Whether the whole of what is called `label` is in the window. For what is
/// scrolled to, in a window of `OPENING_SIZE` and one of `MIN_SIZE`: how much
/// of the list there is room for decides what goes wrong.
pub(super) fn in_sight(harness: &Harness<'static, DrumApp>, label: &str) -> bool {
    let screen = harness.ctx.content_rect();
    let control = harness.query_by_label(label);
    control.is_some_and(|control| screen.contains_rect(control.rect()))
}

fn dark() -> Harness<'static, DrumApp> {
    window(quiet(), 1000.0, egui::Theme::Dark)
}

/// Like [`dark`], with a sound output that has been given the whole pattern,
/// so that what it is told next is only what the test changed.
fn dark_with_sound() -> (Harness<'static, DrumApp>, SharedOutput) {
    let (app, output, _) = with_sound();
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    output.borrow_mut().calls.clear();
    (harness, output)
}

pub(super) fn row<'a>(
    harness: &'a Harness<'static, DrumApp>,
    index: usize,
) -> Result<&'a syzygy_document::model::TrackRow, &'static str> {
    syzygy_document::fixtures::row(&harness.state().model, index)
}

#[test]
fn the_window_draws_in_both_themes_and_at_every_width() {
    for theme in theme::THEMES {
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
fn the_realignment_link_is_underlined_before_hover_in_both_themes() {
    for theme in theme::THEMES {
        let mut harness = window(quiet(), crate::OPENING_SIZE.x, theme);
        harness.run();
        assert!(harness.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Text(text)
            if text.galley.text().starts_with("Realigns every")
            && text.galley.job.sections.iter().any(|section| {
                !section.format.underline.is_empty()
                    && section.format.color == theme::palette(theme).text
            }))
        }));
    }
}

#[test]
fn the_realignment_link_keeps_keyboard_and_reader_actions_when_the_beat_appears() {
    for reader in [false, true] {
        let (mut harness, output) = dark_with_sound();
        let heading = OverviewState::of(&harness.state().model).summary();
        harness.get_by_label("Play").click();
        harness.run();
        let link = harness.get_by_label_contains("Realigns every");
        if reader {
            harness.event(delayed_click(link));
        } else {
            link.focus();
            harness.run();
        }
        output.borrow_mut().transport = Transport::Playing;
        harness.run_steps(3);
        if !reader {
            harness.key_press(egui::Key::Space);
            harness.run_steps(5);
        }
        assert_eq!(output.borrow().calls, [Call::Play]);
        assert!(harness.get_by_label(&heading).accesskit_node().is_focused());
    }
}

#[test]
fn the_realignment_link_is_one_tab_stop_even_when_the_text_wraps() {
    let (mut harness, output) = dark_with_sound();
    harness.set_size(crate::MIN_SIZE);
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().position = 121.0;
    harness.run_steps(3);
    harness.get_by_label("Track 1 own tempo").click_accesskit();
    harness.run_steps(4);
    let link = harness.get_by_label_contains("Realigns every");
    link.focus();
    harness.run_steps(3);
    harness.key_press(egui::Key::Tab);
    harness.run_steps(4);
    assert!(
        harness
            .get_by_label("Limbs not checked")
            .accesskit_node()
            .is_focused()
    );
    let link = harness.get_by_label_contains("Realigns every").rect();
    assert!(!link.intersects(harness.get_by_label("Metronome").rect()));
}

#[test]
fn the_realignment_link_scrolls_with_a_mouse_too() {
    let model = syzygy_document::model::Model::default();
    let heading = OverviewState::of(&model).summary();
    let mut harness = small_window(model, crate::MIN_SIZE);
    super::test_support::glide(&harness, 0.4);
    assert!(!in_sight(&harness, &heading));
    harness.get_by_label_contains("Realigns every").click();
    harness.run();
    assert!(in_sight(&harness, &heading));
    assert!(!harness.get_by_label(&heading).accesskit_node().is_focused());
}

#[test]
fn the_realignment_link_opens_and_focuses_the_overview_or_its_explanation() {
    for size in [crate::MIN_SIZE, crate::OPENING_SIZE] {
        for theme in theme::THEMES {
            for own_tempo in [false, true] {
                let mut model = syzygy_document::model::Model::default();
                if own_tempo {
                    model.set_own_bpm(0, Some(Tempo::clamped(113)));
                }
                let heading = OverviewState::of(&model).summary();
                let mut harness = window(quiet_for(model), size.x, theme);
                harness.set_size(size);
                super::test_support::glide(&harness, 0.4);
                harness.run();
                let expanded = |h: &Harness<'static, DrumApp>| {
                    h.get_by_label(&heading)
                        .accesskit_node()
                        .data()
                        .is_expanded()
                };
                if !own_tempo {
                    harness.get_by_label(&heading).click_accesskit();
                    harness.run();
                    assert_eq!(expanded(&harness), Some(false));
                }
                let link = harness.get_by_label_contains("Realigns every");
                assert_eq!(link.accesskit_node().role(), egui::Role::Link);
                link.focus();
                harness.run();
                harness.key_press(egui::Key::Enter);
                harness.run();
                assert!(in_sight(&harness, &heading), "{size:?} {heading}");
                assert!(harness.get_by_label(&heading).accesskit_node().is_focused());
                if !own_tempo {
                    assert_eq!(expanded(&harness), Some(true));
                }
            }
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
    quiet_for(app.model.clone())
}

#[test]
fn the_tempo_control_changes_the_tempo() {
    let (mut harness, output) = dark_with_sound();
    harness
        .get_by_label("Tempo in beats per minute")
        .set_value_accesskit(133.0);
    harness.run();
    assert_eq!(harness.state().model.bpm, Tempo::clamped(133));
    assert_eq!(output.borrow().calls, vec![Call::Tempo(133)]);
}

#[test]
fn the_master_equalizer_sliders_change_the_bands() {
    let (mut harness, output) = dark_with_sound();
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
    let master = harness.state().model.master.to_settings();
    assert_eq!(output.borrow().calls.last(), Some(&Call::Master(master)));
    // Reset is only enabled while something is changed, and puts everything back.
    harness.get_by_label("Reset master equalizer").click();
    harness.run();
    assert!(harness.state().model.master.eq.is_flat());
}

#[test]
fn the_master_volume_slider_changes_the_volume() {
    let (mut harness, output) = dark_with_sound();
    harness
        .get_by_label("Master volume")
        .set_value_accesskit(40.0);
    harness.run();
    assert_eq!(harness.state().model.master.volume.percent(), 40);
    let master = harness.state().model.master.to_settings();
    assert_eq!(output.borrow().calls, vec![Call::Master(master)]);
    // The slider does not go past its ends.
    harness
        .get_by_label("Master volume")
        .set_value_accesskit(400.0);
    harness.run();
    assert_eq!(harness.state().model.master.volume.percent(), 100);
}

#[test]
fn every_track_has_a_volume_slider() -> TestResult {
    let (mut harness, output) = dark_with_sound();
    let first = row(&harness, 0)?.strip;
    for track in 1..=4 {
        harness.get_by_label(&format!("Track {track} volume"));
    }
    harness
        .get_by_label("Track 2 volume")
        .set_value_accesskit(35.0);
    harness.run();
    assert_eq!(row(&harness, 1)?.strip.volume.percent(), 35);
    // Only that track, and only its strip, is sent.
    let strip = row(&harness, 1)?.strip.to_settings();
    assert_eq!(output.borrow().calls, vec![Call::TrackStrip(1, strip)]);
    assert_eq!(row(&harness, 0)?.strip, first);
    Ok(())
}

#[test]
fn a_tracks_equalizer_is_folded_away_until_it_is_opened() -> TestResult {
    let (mut harness, output) = dark_with_sound();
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
    let strip = row(&harness, 0)?.strip.to_settings();
    assert_eq!(
        output.borrow().calls.last(),
        Some(&Call::TrackStrip(0, strip))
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
    assert_ne!(row(&harness, 0)?.instrument, Instrument::Cowbell);
    harness.get_by_label("Track 1 instrument").click();
    harness.run();
    harness.get_by_label("Cowbell").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.instrument, Instrument::Cowbell);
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
        .get_by_label("Track 1 tuplet steps")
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
fn choosing_another_instrument_cannot_turn_a_chick_into_a_ride_crash() -> TestResult {
    let mut harness = tall(quiet_for(syzygy_document::model::Model::default()));
    assert_eq!(row(&harness, 1)?.selected_sound().key.number(), 44);
    for (instrument, label) in [
        ("Hi-hat", "Pedal · Chick"),
        ("Ride", "Bow · Bright"),
        ("Hi-hat", "Bow · Closed"),
    ] {
        harness.get_by_label("Track 2 instrument").click();
        harness.run();
        harness.get_by_label(instrument).click();
        harness.run();
        assert_eq!(row(&harness, 1)?.sound_label(), label);
    }
    Ok(())
}

#[test]
fn a_track_wav_shows_which_stroke_and_midi_note_it_plays() -> TestResult {
    let mut app = quiet_for(syzygy_document::model::Model::default());
    let mut choice = app.model.rows.get(1).ok_or("no hat")?.sound.clone();
    choice.file = Some("/music/foot.wav".into());
    app.model.set_sound(1, choice);
    let mut harness = tall(app);
    harness.get_by_label("Track 2 sound").click();
    harness.run();
    assert!(
        harness
            .query_by_label("Replaces Pedal · Chick (MIDI 44)")
            .is_some()
    );
    Ok(())
}

#[test]
fn a_single_ride_offers_bow_bell_and_edge_without_changing_the_other_ride() -> TestResult {
    let mut harness = tall(quiet_for(sixteenths(&[
        (Instrument::Ride, "X."),
        (Instrument::Ride, ".x"),
    ])));
    harness.get_by_label("Track 1 instrument").click();
    harness.run();
    assert_eq!(harness.get_all_by_label("Ride").count(), 1);
    assert!(harness.query_by_label("Ride bell").is_none());
    harness.get_by_label("Ride").click();
    harness.run();
    for (name, note) in [
        ("Bell · Clear", 53),
        ("Edge · Crash", 51),
        ("Bow · Dark", 51),
    ] {
        harness.get_by_label("Track 1 sound").click();
        harness.run();
        harness.get_by_label(&format!("Ride · {name}")).click();
        harness.run();
        assert_eq!(row(&harness, 0)?.selected_sound().key.number(), note);
        assert_eq!(row(&harness, 1)?.sound, SoundChoice::builtin(0));
        assert_eq!(
            harness
                .get_by_label("Track 1 sound")
                .accesskit_node()
                .value()
                .as_deref(),
            Some(name)
        );
    }
    Ok(())
}

#[test]
fn all_three_hi_hat_positions_sit_on_one_line_per_stick_area() {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let mut harness = window(
            quiet_for(sixteenths(&[(Instrument::HiHat, "X")])),
            crate::MIN_SIZE.x,
            theme,
        );
        harness.set_size(crate::MIN_SIZE);
        harness.run();
        for menu in ["Track 1 sound", "New instrument"] {
            harness.get_by_label(menu).click();
            harness.run();
            if menu == "New instrument" {
                harness.get_by_label("Hi-hat presets").click();
                harness.run();
            }
            for area in ["Bow", "Edge", "Bell"] {
                let [closed, half, open] = ["Closed", "Half-open", "Open"].map(|position| {
                    let name = format!("Hi-hat · {area} · {position}");
                    assert!(in_sight(&harness, &name), "{menu} {name}");
                    harness.get_by_label(&name).rect()
                });
                assert!(
                    closed.right() < half.left() && half.right() < open.left(),
                    "{menu} {area} {closed:?} {half:?} {open:?}"
                );
                assert!(
                    closed.y_range().contains(half.center().y)
                        && half.y_range().contains(open.center().y)
                );
            }
            for pedal in ["Hi-hat · Pedal · Chick", "Hi-hat · Foot splash"] {
                assert!(in_sight(&harness, pedal), "{menu} {pedal}");
            }
            harness.key_press(egui::Key::Escape);
            harness.run();
        }
    }
}

#[test]
fn the_latency_value_stays_with_its_label_beside_a_limb_warning() {
    let mut model = syzygy_document::model::Model::default();
    model.set_sound(1, SoundChoice::builtin(2));
    let (app, output, _) = with_sound_for(model);
    output.borrow_mut().latency = Some(std::time::Duration::from_micros(5_300));
    let mut harness = window(app, crate::OPENING_SIZE.x, egui::Theme::Dark);
    harness.run();
    let label = "Output latency 5.3 ms";
    let normal = harness.get_by_label(label).rect();
    harness.set_size(crate::MIN_SIZE);
    harness.run();
    harness.get_by_label("9 limb conflicts");
    let narrow = harness.get_by_label(label).rect();
    assert!(in_sight(&harness, label));
    assert!(
        narrow.height() <= normal.height() + 1.0,
        "{normal:?} {narrow:?}"
    );
}

#[test]
fn the_hat_menu_includes_all_three_stick_areas_and_both_pedal_strokes() -> TestResult {
    let mut harness = tall(quiet_for(sixteenths(&[(Instrument::HiHat, "X")])));
    for (label, note) in [
        ("Bow · Closed", 42),
        ("Edge · Half-open", 46),
        ("Bell · Open", 46),
        ("Pedal · Chick", 44),
        ("Foot splash", 46),
    ] {
        harness.get_by_label("Track 1 sound").click();
        harness.run();
        harness.get_by_label(&format!("Hi-hat · {label}")).click();
        harness.run();
        assert_eq!(row(&harness, 0)?.selected_sound().key.number(), note);
        assert_eq!(
            harness
                .get_by_label("Track 1 sound")
                .accesskit_node()
                .value()
                .as_deref(),
            Some(label)
        );
    }
    Ok(())
}

#[test]
fn a_custom_sound_is_listed_as_chosen_and_can_be_replaced() -> TestResult {
    let mut app = quiet();
    app.model
        .set_sound(0, SoundChoice::file("/music/snap.wav".into()));
    let mut harness = window(app, 1000.0, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 1 sound").click();
    harness.run();
    // The file is shown in the list, and clicking it changes nothing.
    let file = harness.get_all_by_label("snap.wav").last();
    file.ok_or("it is not in the list")?.click();
    harness.run();
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    let kept = SoundChoice::file("/music/snap.wav".into());
    assert_eq!(row(&harness, 0)?.sound, kept);
    harness.get_by_label("Track 1 sound").click();
    harness.run();
    harness.get_by_label("Ride · Bow · Dark").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.sound, SoundChoice::builtin(1));
    Ok(())
}

#[test]
fn the_length_buttons_resize_the_cell_and_stop_at_both_limits() -> TestResult {
    let mut harness = dark();
    let original = row(&harness, 0)?.cell.len().get();
    harness
        .get_by_label("Track 1 longer cell")
        .click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.cell.len().get(), original + 1);
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.cell.len().get(), original - 1);

    // At one step the minus does nothing; at the longest cell the plus does nothing.
    harness.state_mut().model.set_length(0, 1);
    harness.run();
    harness
        .get_by_label("Track 1 shorter cell")
        .click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.cell.len().get(), 1);
    harness.state_mut().model.set_length(0, MAX_CELL_LEN);
    harness.run();
    harness
        .get_by_label("Track 1 longer cell")
        .click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.cell.len().get(), MAX_CELL_LEN);
    Ok(())
}

#[test]
fn a_disabled_click_cannot_shorten_a_new_cell() -> TestResult {
    check_length_click(1, "Track 1 shorter cell", "X")
}

#[test]
fn a_disabled_click_cannot_extend_a_new_cell() -> TestResult {
    check_length_click(MAX_CELL_LEN, "Track 1 longer cell", "Xg.")
}

fn check_length_click(limit: usize, label: &str, resized: &str) -> TestResult {
    let mut h = dark();
    h.state_mut().model.set_length(0, limit);
    h.run();
    assert!(is_off(&h, label));
    let old = delayed_click(h.get_by_label(label));
    h.get_by_label("Track 1 notation")
        .set_text_value_accesskit("Xg");
    h.run();
    assert!(!is_off(&h, label));
    h.event(old);
    h.run();
    assert_eq!(row(&h, 0)?.notation, "Xg");
    h.get_by_label(label).click_accesskit();
    h.run();
    assert_eq!(row(&h, 0)?.notation, resized);
    Ok(())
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
    let (mut harness, output) = dark_with_sound();
    harness.get_by_label("Remove track 2").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), 3);
    assert!(
        output
            .borrow()
            .calls
            .iter()
            .any(|call| call.arrangement().is_some())
    );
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
    let mut model = four_tracks();
    if let Some(row) = model.rows.get_mut(1) {
        row.step = StepChoice::DEFAULT_TUPLET;
    }
    model.set_own_bpm(2, Some(Tempo::clamped(133)));
    model.set_notation(0, "Xxg.");
    for theme in theme::THEMES {
        let mut harness = window(
            with_model(fake::host([Ok(Rc::clone(&output))]), model.clone()),
            crate::OPENING_SIZE.x,
            theme,
        );
        // The extra tuplet controls wrap. Keep all four rows on screen.
        harness.set_size(crate::OPENING_SIZE);
        {
            let mut state = output.borrow_mut();
            state.transport = Transport::Playing;
            state.position = 1.3;
        }
        harness.step();
        harness.step();
        harness.get_by_label("Stop");
        // The snare's faster clock leaves room for a marker above the step.
        // The other tracks use a ring around their step.
        let ring = theme::playhead_ring(theme);
        let (_, boxes) = painted(&harness);
        let rings: Vec<_> = boxes.iter().filter(|drawn| drawn.stroke == ring).collect();
        assert_eq!(rings.len(), 3);
        for square in [
            "Track 1 step 2: stroke",
            "Track 2 step 2: rest",
            "Track 4 step 3: rest",
        ] {
            assert!(in_sight(&harness, square), "{square}");
            let square = harness.get_by_label(square).rect();
            assert!(
                rings.iter().any(|ring| square.contains(ring.rect.center())),
                "{square:?}"
            );
        }
        let label = "Track 3 step 2: rest";
        assert!(in_sight(&harness, label));
        let snare = harness.get_by_label(label).rect();
        let markers = boxes
            .iter()
            .filter(|b| b.fill == ring.color && snare.contains_rect(b.rect));
        assert_eq!(markers.count(), 1);
        // At a slower tempo the same row has room for the full outline.
        harness
            .state_mut()
            .model
            .set_own_bpm(2, Some(Tempo::clamped(110)));
        harness.run_steps(2);
        let snare = harness.get_by_label(label).rect();
        let (_, boxes) = painted(&harness);
        assert_eq!(boxes.iter().filter(|b| b.stroke == ring).count(), 4);
        assert!(
            boxes
                .iter()
                .any(|b| b.stroke == ring && snare.contains(b.rect.center()))
        );
    }
}

#[test]
fn a_track_with_a_closed_equalizer_that_is_set_says_so() {
    // The colours of the two letters on the button, for the four tracks.
    let colours = |harness: &Harness<'static, DrumApp>| {
        let mut found = Vec::new();
        for clipped in &harness.output().shapes {
            if let egui::Shape::Text(text) = &clipped.shape
                && text.galley.text() == "EQ"
            {
                let format = text.galley.job.sections.first();
                found.push(format.map(|section| section.format.color));
            }
        }
        found
    };
    let mut model = four_tracks();
    let flat = tall(with_model(fake::host([]), model.clone()));
    if let Some(row) = model.rows.get_mut(1) {
        row.strip.eq.low = 6;
    }
    let set = tall(with_model(fake::host([]), model));
    let (flat, set) = (colours(&flat), colours(&set));
    assert_eq!((flat.len(), set.len()), (4, 4));
    let differs: Vec<_> = flat
        .iter()
        .zip(&set)
        .map(|(flat, set)| flat != set)
        .collect();
    assert_eq!(differs, [false, true, false, false]);
}

#[test]
fn eframe_can_run_the_window() {
    let mut harness = Harness::new_eframe(|_| quiet());
    harness.run();
    harness.get_by_label("Play");
}

#[test]
fn the_tuplet_wraps_as_one_phrase_clear_of_the_volume_slider() -> TestResult {
    // At 928 points even the two widest numbers just fit on the first line.
    let widest = StepChoice::Tuplet {
        strokes: 32,
        beats: 32,
    };
    for (width, step) in [
        (crate::MIN_SIZE.x, StepChoice::DEFAULT_TUPLET),
        (928.0, widest),
    ] {
        let mut app = quiet();
        syzygy_document::fixtures::row_mut(&mut app.model, 1)?.step = step;
        let mut harness = Harness::builder()
            .with_size(egui::vec2(width, crate::MIN_SIZE.y))
            .with_context_setup(theme::install)
            .build_eframe(|_| app);
        harness.run();
        let strokes = harness.get_by_label("Track 2 tuplet steps").rect();
        let beats = harness.get_by_label("beats").rect();
        // The percentage field and the slider have the same accessible name.
        let slider = harness
            .get_by_role_and_label(egui::Role::Slider, "Track 2 volume")
            .rect();
        assert!(
            beats.y_range().contains(strokes.center().y),
            "split tuplet at {width}"
        );
        assert!(
            beats.right() + theme::GRID <= slider.left(),
            "{beats:?} near {slider:?}"
        );
    }
    Ok(())
}

#[test]
fn no_control_of_a_row_comes_near_its_volume_slider_at_any_width() -> TestResult {
    check_slider_clearance(false)?;
    check_slider_clearance(true)
}

// One pass through the tree for the named controls of all eight rows.
// The volume slider and its number share the same name.
fn track_controls(
    harness: &Harness<'static, DrumApp>,
) -> std::collections::BTreeMap<String, Vec<egui::Rect>> {
    let mut controls = std::collections::BTreeMap::new();
    for node in harness.root().children_recursive() {
        let item = node.accesskit_node();
        if let Some(name) = item.label()
            && name.starts_with("Track ")
            && (!name.ends_with(" volume") || item.role() == egui::Role::Slider)
        {
            controls
                .entry(name)
                .or_insert_with(Vec::new)
                .push(node.rect());
        }
    }
    controls
}

fn check_slider_clearance(with_percentage: bool) -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    const WIDEST_WINDOW: u16 = 2000;
    let widest = StepChoice::Tuplet {
        strokes: 32,
        beats: 32,
    };
    let steps = [
        StepChoice::Sixteenth,
        StepChoice::EighthTriplet,
        StepChoice::DEFAULT_TUPLET,
        widest,
    ];
    // Every kind of step twice: with the master tempo, and with its own.
    let mut model = sixteenths(&[(Instrument::Kick, "X..."); 8]);
    for (index, step) in steps.into_iter().chain(steps).enumerate() {
        let row = syzygy_document::fixtures::row_mut(&mut model, index)?;
        row.step = step;
        row.swing = with_percentage.then_some(Swing::Sixteenth(SwingAmount::DEFAULT));
        if index >= steps.len() {
            model.set_own_bpm(index, Some(Tempo::clamped(133)));
        }
    }
    let mut harness = small_window(model, crate::MIN_SIZE);
    // A control is too near in a band of eight widths, so no band falls between two of these.
    for points in (820_u16..=WIDEST_WINDOW).step_by(4) {
        let width = f32::from(points);
        harness.set_size(egui::vec2(width, crate::MIN_SIZE.y));
        harness.run();
        let controls = track_controls(&harness);
        let percentages = if with_percentage { 8 } else { 0 };
        let phrase =
            [("steps over", 4), ("beats", 4), ("%", percentages)].map(|(text, expected)| {
                let rects: Vec<_> = harness
                    .query_all_by_label(text)
                    .map(|node| node.rect())
                    .collect();
                assert_eq!(rects.len(), expected, "missing {text:?} at {width}");
                (text, rects)
            });
        for (index, step) in steps.into_iter().chain(steps).enumerate() {
            let track = index + 1;
            let rect_of = |name| {
                let key = format!("Track {track} {name}");
                match controls.get(&key).map(Vec::as_slice) {
                    Some([rect]) => Ok(*rect),
                    _ => Err(format!("missing or duplicated {key} at {width}")),
                }
            };
            let slider = rect_of("volume")?;
            let mut names = vec![
                "step duration",
                "own tempo",
                "swing",
                "shorter cell",
                "longer cell",
                "notation",
            ];
            if with_percentage {
                let menu = rect_of("swing")?;
                let number = rect_of("swing percentage")?;
                let unit = phrase
                    .last()
                    .and_then(|(_, rects)| rects.get(index))
                    .ok_or("no %")?;
                assert!(
                    menu.y_range().contains(number.center().y)
                        && unit.y_range().contains(number.center().y),
                    "split swing on track {track} at {width}: {menu:?} {number:?} {unit:?}"
                );
                names.push("swing percentage");
            }
            if matches!(step, StepChoice::Tuplet { .. }) {
                names.extend(["tuplet steps", "tuplet beats"]);
            }
            if index >= steps.len() {
                names.push("own tempo BPM");
            }
            let mut boxes = Vec::new();
            for name in names {
                boxes.push((name, rect_of(name)?));
            }
            let texts = phrase
                .iter()
                .flat_map(|(text, rects)| rects.iter().map(|rect| (*text, *rect)));
            for (name, rect) in boxes.into_iter().chain(texts) {
                if points == WIDEST_WINDOW && name == "notation" {
                    assert!(
                        rect.y_range().contains(slider.center().y),
                        "track {track} still wraps at {width}"
                    );
                }
                assert!(
                    rect.bottom() <= slider.top()
                        || rect.top() >= slider.bottom()
                        || rect.right() + theme::GRID <= slider.left(),
                    "{name:?} of track {track} at {width}: {rect:?} near {slider:?}"
                );
            }
        }
    }
    Ok(())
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
                row.strip.volume = Volume::clamped(volume);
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
        assert!(first.is_sorted_by(|left, right| left < right));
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
pub(super) struct Painted {
    from: egui::Pos2,
    to: egui::Pos2,
    pub(super) width: f32,
    pub(super) colour: egui::Color32,
}

/// A rectangle the window painted, filled and outlined as it was asked to be.
pub(super) struct Boxed {
    rect: egui::Rect,
    corners: egui::CornerRadius,
    stroke_kind: egui::StrokeKind,
    fill: egui::Color32,
    pub(super) stroke: egui::Stroke,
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
            stroke_kind: rect.stroke_kind,
            fill: rect.fill,
            stroke: rect.stroke,
        }),
        _ => {}
    }
}

/// Every straight line and every rectangle of the last frame.
pub(super) fn painted(harness: &Harness<'static, DrumApp>) -> (Vec<Painted>, Vec<Boxed>) {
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

/// Seven, four, eight and three steps give 42 beats across three lines.
fn three_lines() -> syzygy_document::model::Model {
    sixteenths(&[
        (Instrument::Ride, "X......"),
        (Instrument::HiHat, "X..."),
        (Instrument::Snare, "..X....."),
        (Instrument::Kick, "X.."),
    ])
}

#[test]
fn the_overview_says_in_words_what_it_shows() {
    let mut harness = dark();
    harness.run();
    harness.get_by_label("Overview: 15 beats, 4 tracks, limbs meet 22 times");
}

#[test]
fn choosing_a_limb_changes_the_score_and_undo_but_sends_no_audio() -> TestResult {
    use syzygy_engine::Limb::RightHand;
    let (app, output, _) = with_sound_for(sixteenths(&[
        (Instrument::Ride, "X"),
        (Instrument::HiHat, "g"),
    ]));
    let mut harness = tall(app);
    output.borrow_mut().calls.clear();
    for track in [1, 2] {
        harness.get_by_label(&format!("Track {track} limb")).click();
        harness.run();
        assert!(harness.query_by_label("Left foot").is_none());
        harness.get_by_label("Right hand").click();
        harness.run();
        assert_eq!(row(&harness, track - 1)?.limb, Some(RightHand));
    }
    let warning = "Beat 1 · Tracks 1, 2 need the same right hand";
    let hint = "Choose Either hand on track 1.";
    harness.get_by_label(hint);
    harness.get_by_label(warning);
    assert!(harness.query_by_label("Next conflict").is_none());
    harness.get_by_label("Undo").click();
    harness.run();
    assert_eq!(row(&harness, 1)?.limb, None);
    assert!(harness.query_by_label(hint).is_none());
    assert!(harness.query_by_label(warning).is_none());
    harness.get_by_label("Redo").click();
    harness.run();
    harness.get_by_label(warning);
    harness.get_by_label("Track 1 limb").click();
    harness.run();
    harness.get_by_label("Either hand").click();
    harness.run();
    assert_eq!(row(&harness, 0)?.limb, None);
    assert!(harness.query_by_label(warning).is_none());
    assert!(
        output.borrow().calls.is_empty(),
        "{:?}",
        output.borrow().calls
    );
    Ok(())
}

#[test]
fn choosing_a_limb_on_a_pedal_reaches_only_feet() -> TestResult {
    let mut harness = tall(quiet_for(syzygy_document::model::Model::default()));
    harness.get_by_label("Track 2 limb").click();
    harness.run();
    harness.get_by_label("Automatic · Left foot");
    assert!(harness.query_by_label("Right hand").is_none());
    harness.get_by_label("Right foot").click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 1)?.limb, Some(syzygy_engine::Limb::RightFoot));
    harness.get_by_label("Choose Left foot on track 2.");
    let warning = "Beat 1 · Tracks 2, 4 need the same right foot";
    harness.get_by_label(warning);
    harness.get_by_label("Track 2 limb").click_accesskit();
    harness.run();
    harness.get_by_label("Left foot").click_accesskit();
    harness.run();
    assert!(harness.query_by_label(warning).is_none());
    Ok(())
}

#[test]
fn the_notation_key_leaves_the_invalid_symbol_and_its_correction_in_sight() {
    for size in [crate::MIN_SIZE, crate::OPENING_SIZE] {
        let model = sixteenths(&[(Instrument::Ride, "X...")]);
        let mut harness = small_window(model, size);
        let field = "Track 1 notation";
        harness.get_by_label(field).click();
        harness.run();
        harness.event(egui::Event::Text("?".into()));
        harness.run();
        harness.hover_at(egui::Pos2::ZERO);
        harness.run_steps(6);
        harness.get_by_label(field).hover();
        harness.run_steps(8);
        let key = harness
            .get_by_label("X accent · x stroke · g ghost · . rest")
            .rect();
        let error = harness
            .get_by_label("'?' is not a step. Use X accent, x stroke, g ghost or . rest.")
            .rect();
        assert!(!key.intersects(error), "{key:?} over {error:?}");
    }
}

#[test]
fn the_track_controls_explain_themselves_on_hover() {
    for (control, help) in [
        ("mute", "Mute this track"),
        ("solo", "Solo: hear only the soloed tracks"),
        ("notation", "X accent · x stroke · g ghost · . rest"),
    ] {
        let mut harness = dark();
        harness.get_by_label(&format!("Track 1 {control}")).hover();
        harness.run_steps(8);
        harness.get_by_label(help);
    }
}

#[test]
fn hovering_a_step_shows_the_track_and_step_used_in_limb_warnings() {
    let mut harness = tall(quiet_for(syzygy_document::model::Model::default()));
    harness.get_by_label("Track 3 step 5: accent").hover();
    harness.run_steps(8);
    harness.get_by_label_contains("Track 3 step 5: accent\nClick to cycle");
}

#[test]
fn the_limb_warning_reaches_the_reason_and_the_exact_steps_at_both_window_sizes() {
    for size in [crate::MIN_SIZE, crate::OPENING_SIZE] {
        let mut model = syzygy_document::model::Model::default();
        model.set_sound(1, SoundChoice::builtin(2));
        let heading = OverviewState::of(&model).summary();
        let mut harness = window(quiet_for(model), size.x, egui::Theme::Dark);
        harness.set_size(size);
        harness.run();
        let warning = "9 limb conflicts";
        assert!(in_sight(&harness, warning), "{size:?}");
        for _ in 0..2 {
            harness.get_by_label(warning).click_accesskit();
            harness.run();
            assert!(harness.get_by_label(&heading).accesskit_node().is_focused());
            for label in [
                "Beat 2 · Tracks 1, 2, 3 need more than two hands",
                "Track 1 step 5 (Ride · Bow)   /   Track 2 step 1 (Hi-hat · Bow · Open)   /   Track 3 step 5 (Snare · Centre)",
                "Next conflict",
            ] {
                assert!(
                    in_sight(&harness, label),
                    "{label} at {size:?}, heading {:?}, target {:?}",
                    harness.get_by_label(&heading).rect(),
                    harness.query_by_label(label).map(|node| node.rect())
                );
            }
            harness.get_by_label(&heading).click();
            harness.run();
            assert!(harness.query_by_label("Next conflict").is_none());
        }
    }
}

#[test]
fn reading_the_same_limb_check_and_steps_again_needs_no_allocation() {
    let mut model = syzygy_document::model::Model::default();
    model.set_sound(1, SoundChoice::builtin(2));
    let mut cache = syzygy_document::model::OverviewCache::of(&model);
    let pattern = model.pattern();
    assert!(cache.conflict_at(0).is_some());
    let measured = allocation_counter::measure(|| {
        assert!(cache.same_limbs(&model));
        assert!(!cache.refresh(&pattern, &model));
        std::hint::black_box(cache.summary());
        std::hint::black_box(cache.limb_notice());
        std::hint::black_box(cache.conflict_at(0));
    });
    assert_eq!(measured.count_total, 0);
}

#[test]
fn the_limb_notice_distinguishes_unchecked_from_clear_and_follows_undo() {
    let mut harness = window(
        quiet_for(syzygy_document::model::Model::default()),
        1000.0,
        egui::Theme::Dark,
    );
    harness.run();
    let text = "Limbs not checked";
    assert!(harness.query_by_label(text).is_none());
    harness.get_by_label("Track 1 own tempo").click();
    harness.run();
    assert!(in_sight(&harness, text));
    harness.get_by_label(text).click();
    harness.run();
    let reason = OverviewState::OwnTempo.summary();
    assert!(in_sight(&harness, &reason));
    harness.get_by_label("Undo").click();
    harness.run();
    assert!(harness.query_by_label(text).is_none());
}

#[test]
fn limb_conflicts_can_be_read_one_by_one_without_seeing_the_chart() {
    let mut model = syzygy_document::model::Model::default();
    model.set_sound(1, syzygy_document::model::SoundChoice::builtin(2));
    let mut harness = tall(quiet_for(model));
    harness.get_by_label("Choose the sound Pedal · Chick on track 2.");
    harness.get_by_label("Beat 2 · Tracks 1, 2, 3 need more than two hands");
    harness.get_by_label("Next conflict").click();
    harness.run();
    harness.get_by_label("Beat 8 · Tracks 1, 2, 3 need more than two hands");
    harness.get_by_label("Track 1 step 1 (Ride · Bow)   /   Track 2 step 1 (Hi-hat · Bow · Open)   /   Track 3 step 5 (Snare · Centre)");
    harness.get_by_label("Previous conflict").click();
    harness.run();
    harness.get_by_label("Beat 2 · Tracks 1, 2, 3 need more than two hands");
    harness.get_by_label("Previous conflict").click();
    harness.run();
    harness.get_by_label("Beat 40 · Tracks 1, 2, 3 need more than two hands");
    harness.get_by_label("Track 2 sound").click_accesskit();
    harness.run();
    harness
        .get_by_label("Hi-hat · Pedal · Chick")
        .click_accesskit();
    harness.run();
    harness.get_by_label("Overview: 42 beats, 4 tracks, limbs meet 52 times");
}

#[test]
fn the_overview_draws_every_meeting_once_and_follows_the_pattern() -> TestResult {
    let mut harness = tall(quiet());
    assert_eq!(meeting_marks(&harness).len(), 22);
    // Editing a track changes the picture, in the frame after the edit and with no further input.
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    let state = OverviewState::of(&harness.state().model);
    assert_eq!(*harness.state().overview.state(), state);
    let meetings = state.overview().ok_or("no overview")?.meetings().len();
    assert_ne!(meetings, 22);
    assert_eq!(meeting_marks(&harness).len(), meetings);
    harness.get_by_label(&state.summary());
    Ok(())
}

#[test]
fn a_meeting_is_drawn_at_the_start_and_the_cycle_ends_the_last_line() -> TestResult {
    let harness = tall(quiet_for(three_lines()));
    // 42 beats over three lines: one cycle-end mark, in the accent colour and twice as thick as a beat line.
    let ends = lines_of(&harness, 2.0, theme::palette(egui::Theme::Dark).accent);
    assert_eq!(ends.len(), 1);
    // Beat lines are painted for each of the 42 beats.
    let beats = beat_xs(&harness);
    assert_eq!(beats.len(), 42);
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
fn a_meeting_rings_the_boxes_that_take_part() {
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
}

#[test]
fn the_playhead_moves_across_the_overview_and_is_not_there_when_stopped() -> TestResult {
    let (app, output, _) = with_sound_for(three_lines());
    let mut harness = tall(app);
    let playhead = theme::playhead_ring(egui::Theme::Dark);
    let head =
        |harness: &Harness<'static, DrumApp>| lines_of(harness, playhead.width, playhead.color);
    assert!(head(&harness).is_empty());
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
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
    output.borrow_mut().transport = Transport::Stopped;
    harness.step();
    assert!(head(&harness).is_empty());
    Ok(())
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
    app.model.rows.last_mut().ok_or("no row")?.muted = true;
    let muted = tall(app);
    // Every accent of the kick lane (one in each pass of its cell) is dimmed.
    assert_eq!(dimmed(&muted), 20);
    // The meetings are still drawn: they belong to the pattern, not to what is heard.
    assert_eq!(meeting_marks(&muted).len(), 22);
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
    // The other files need no overview.
    for label in ["Export MIDI…", "Export WAV…"] {
        assert!(!is_off(&harness, label), "{label}");
    }
}

#[test]
fn losing_the_overview_cannot_cancel_a_press_on_another_export() {
    for format in [Export::Midi, Export::Wav] {
        let (mut harness, _menu, _output, host) = with_menu();
        let press = delayed_click(harness.get_by_label(format.label()));
        harness
            .state_mut()
            .model
            .set_own_bpm(1, Some(Tempo::clamped(133)));
        harness.event(press);
        harness.run();
        assert_eq!(host.borrow().asked, [FileRequest::Export(format)]);
    }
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
    assert_eq!(meeting_marks(&harness).len(), 22);
    harness.get_by_label_contains("Overview: 15 beats").click();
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
pub(super) fn repaint_delay(harness: &Harness<'static, DrumApp>) -> Option<std::time::Duration> {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|viewport| viewport.repaint_delay)
}

#[test]
fn the_first_narrow_frame_paints_the_wrapped_master_equalizer() {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let (app, output, _) = with_sound();
        output.borrow_mut().latency = Some(std::time::Duration::from_millis(5));
        let mut h = window(app, 1000.0, theme);
        h.run();
        h.set_size(crate::MIN_SIZE);
        // An idle window with a working output may get no second frame.
        h.step();
        for label in ["Low", "Mid", "High"] {
            let visible = h.output().shapes.iter().any(|clipped| {
                let egui::Shape::Text(text) = &clipped.shape else {
                    return false;
                };
                let bounds = egui::Rect::from_min_size(text.pos, text.galley.size());
                text.galley.text() == label && clipped.clip_rect.contains_rect(bounds)
            });
            assert!(visible, "{label} clipped after resize");
        }
        h.run();
        h.step();
        assert_eq!(repaint_delay(&h), Some(std::time::Duration::MAX));
    }
}

#[test]
fn a_window_standing_still_asks_for_no_more_frames() {
    // With a sound output: without one the window looks for it once a second.
    let mut harness = tall(with_sound().0);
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
    let app = with_sound().0.with_menu_events(receiver);
    let mut harness = tall(app);
    harness.get_by_label("Track 3 step 2: rest").click();
    harness.run();
    assert_ne!(meeting_marks(&harness).len(), 22);
    sender.send(MenuAction::Undo)?;
    harness.step();
    // The overview of this frame was drawn before the undo took the edit
    // back, so another frame is asked for, and that one has the old meetings.
    assert_eq!(repaint_delay(&harness), Some(std::time::Duration::ZERO));
    harness.run();
    assert_eq!(meeting_marks(&harness).len(), 22);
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
            &row(&harness, index)?.instrument,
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
    let harness = tall(quiet_for(three_lines()));
    let words = texts(&harness);
    // 42 beats on three lines: each lane's name is at the left of each.
    for name in [
        "1 Ride · Bow",
        "2 Hi-hat · Bow · Closed",
        "3 Snare · Centre",
        "4 Kick · RF",
    ] {
        assert_eq!(
            words.iter().filter(|word| *word == name).count(),
            3,
            "{name}"
        );
    }
    for beat in ["1", "42"] {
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
    Ok(quiet_for(model_from(json)?))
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

/// A window of `size` with a sound output, showing `model`, after its first frames.
fn small_window(
    model: syzygy_document::model::Model,
    size: egui::Vec2,
) -> Harness<'static, DrumApp> {
    let (app, _, _) = with_sound_for(model);
    let mut harness = Harness::builder()
        .with_size(size)
        .with_context_setup(theme::install)
        .build_eframe(|_| app);
    harness.run();
    harness
}

#[test]
fn many_missing_sounds_leave_the_tracks_in_sight() -> TestResult {
    let directory = tempfile::tempdir()?;
    let long = "a very long name of a sound file ".repeat(6);
    let mut model = four_tracks();
    while model.rows.len() < MAX_TRACKS {
        model.add_row();
    }
    for index in 0..MAX_TRACKS {
        let path = directory.path().join(format!("{long}{index}.wav"));
        model.set_sound(index, SoundChoice::file(path));
    }
    for size in [
        crate::MIN_SIZE,
        egui::vec2(1000.0, 560.0),
        crate::OPENING_SIZE,
    ] {
        let harness = small_window(model.clone(), size);
        let status = harness.state().shown().ok_or("no status")?;
        let start = format!(
            "16 sound files could not be loaded; using synthesised sounds instead (first: could not read {long}0.wav"
        );
        assert!(status.text.starts_with(&start), "{}", status.text);
        assert!(!status.text.contains(&format!("{long}1.wav")));

        // The chip is one line high, as one with a short text is.
        let chip = harness.get_by_label(&status.text).rect();
        let mut short = small_window(four_tracks(), size);
        short.state_mut().tell(Ok("Saved".to_owned()));
        short.run();
        let one_line = short.get_by_label("Saved").rect().height();
        assert!(
            (chip.height() - one_line).abs() < 0.5,
            "{chip:?} {one_line}"
        );
        assert!(chip.right() <= size.x, "{chip:?}");

        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let field = harness.get_by_label("Track 1 notation").rect();
        assert!(window.contains_rect(field), "{field:?} outside {size:?}");
    }
    Ok(())
}

#[test]
fn narrow_steps_keep_their_ink_focus_and_playhead() -> TestResult {
    use syzygy_engine::Step;
    for subdivision in [
        StepChoice::Sixteenth,
        StepChoice::Eighth,
        StepChoice::Tuplet {
            strokes: 32,
            beats: 1,
        },
    ] {
        let mut model = sixteenths(&[(Instrument::Ride, "Xxg.")]);
        model.bpm = Tempo::clamped(40);
        model.set_own_bpm(0, Some(Tempo::clamped(240)));
        syzygy_document::fixtures::row_mut(&mut model, 0)?.step = subdivision;
        let (app, output, _) = with_sound_for(model);
        let mut harness = window(app, crate::OPENING_SIZE.x, egui::Theme::Dark);
        harness.run();
        let label = "Track 1 step 1: accent";
        harness.get_by_label(label).focus();
        output.borrow_mut().transport = Transport::Playing;
        harness.run_steps(3);
        let (_, boxes) = painted(&harness);
        let theme = egui::Theme::Dark;
        for (index, (step, name)) in [
            (Step::Accent, "accent"),
            (Step::Stroke, "stroke"),
            (Step::Ghost, "ghost"),
            (Step::Rest, "rest"),
        ]
        .into_iter()
        .enumerate()
        {
            let square = harness
                .get_by_label(&format!("Track 1 step {}: {name}", index + 1))
                .rect();
            let look = theme::step_look(theme, Instrument::Ride, step);
            let ink = if step == Step::Rest {
                look.outline.color
            } else {
                look.fill
            };
            assert!(
                boxes.iter().any(|b| square.contains(b.rect.center())
                    && b.fill == ink
                    && b.rect.width() >= 2.0),
                "{name} at {square:?}"
            );
        }
        let first = harness.get_by_label(label).rect();
        let focus = harness.ctx.style_of(theme).visuals.selection.stroke;
        // The narrowest tiles have no room for an outline over the ink.
        let ink = boxes
            .iter()
            .find(|b| {
                first.contains(b.rect.center())
                    && b.fill == theme::step_look(theme, Instrument::Ride, Step::Accent).fill
            })
            .ok_or("no accent")?
            .rect;
        for (marker, band) in [
            (theme::playhead_ring(theme), first.with_max_y(ink.top())),
            (focus, first.with_min_y(ink.bottom())),
        ] {
            assert!(
                boxes.iter().any(|b| b.fill == marker.color
                    && band.contains_rect(b.rect)
                    && b.rect.is_positive()),
                "{marker:?}"
            );
        }
    }
    Ok(())
}

#[test]
fn on_narrow_steps_a_mark_is_on_one_step_and_nothing_covers_the_ink() -> TestResult {
    use syzygy_engine::Step;
    let mut model = sixteenths(&[(Instrument::Ride, "Xxg.")]);
    model.bpm = Tempo::clamped(40);
    model.set_own_bpm(0, Some(Tempo::clamped(240)));
    let (app, output, _) = with_sound_for(model);
    let mut harness = window(app, crate::OPENING_SIZE.x, egui::Theme::Dark);
    harness.run();
    let square = |harness: &Harness<'static, DrumApp>, step: &str| {
        harness.get_by_label(&format!("Track 1 step {step}")).rect()
    };
    harness.get_by_label("Track 1 step 2: stroke").focus();
    output.borrow_mut().transport = Transport::Playing;
    harness.run_steps(3);
    let (_, boxes) = painted(&harness);
    let theme = egui::Theme::Dark;
    for (name, step) in [
        ("1: accent", Step::Accent),
        ("2: stroke", Step::Stroke),
        ("3: ghost", Step::Ghost),
    ] {
        let middle = square(&harness, name).center();
        let top = boxes.iter().rev().find(|b| b.rect.contains(middle));
        let ink = theme::step_look(theme, Instrument::Ride, step).fill;
        assert_eq!(top.ok_or("nothing painted")?.fill, ink, "{name}");
    }
    // As high as the gap above and below the ink.
    let steps = square(&harness, "1: accent").union(square(&harness, "4: rest"));
    let focus = harness.ctx.style_of(theme).visuals.selection.stroke.color;
    for (mark, on) in [
        (theme::playhead_ring(theme).color, "1: accent"),
        (focus, "2: stroke"),
    ] {
        let marked = boxes
            .iter()
            .filter(|b| b.fill == mark && steps.contains(b.rect.center()));
        let places: Vec<_> = marked
            .map(|b| (b.rect.x_range(), b.rect.height()))
            .collect();
        assert_eq!(places, [(square(&harness, on).x_range(), 2.0)], "{on}");
    }
    Ok(())
}

#[test]
fn a_narrow_rest_is_shorter_than_a_ghost() -> TestResult {
    use syzygy_engine::Step;
    let mut model = sixteenths(&[(Instrument::Ride, "g.")]);
    model.bpm = Tempo::clamped(40);
    model.set_own_bpm(0, Some(Tempo::clamped(120)));
    let harness = window(quiet_for(model), crate::OPENING_SIZE.x, egui::Theme::Dark);
    let (_, boxes) = painted(&harness);
    let height = |name: &str, colour: egui::Color32| {
        let square = harness.get_by_label(name).rect();
        let mut inks = boxes.iter().filter(|b| b.fill == colour);
        inks.find(|b| square.contains_rect(b.rect))
            .map(|b| b.rect.height())
    };
    let look = |step| theme::step_look(egui::Theme::Dark, Instrument::Ride, step);
    let ghost = height("Track 1 step 1: ghost", look(Step::Ghost).fill).ok_or("no ghost")?;
    let rest = height("Track 1 step 2: rest", look(Step::Rest).outline.color).ok_or("no rest")?;
    assert!(rest > 0.0 && rest < ghost * 0.5, "{rest} beside {ghost}");
    Ok(())
}

#[test]
fn the_marks_on_a_narrow_rest_stay_at_the_edges_of_the_step() -> TestResult {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let mut fast = sixteenths(&[(Instrument::Ride, ".g")]);
        fast.bpm = Tempo::clamped(40);
        fast.set_own_bpm(0, Some(Tempo::clamped(240)));
        check_narrow_rest(fast, theme)?;
        let mut thirty_seconds = sixteenths(&[(Instrument::Ride, ".g")]);
        syzygy_document::fixtures::row_mut(&mut thirty_seconds, 0)?.step = StepChoice::Tuplet {
            strokes: 8,
            beats: 1,
        };
        check_narrow_rest(thirty_seconds, theme)?;
    }
    Ok(())
}

fn check_narrow_rest(model: syzygy_document::model::Model, theme: egui::Theme) -> TestResult {
    let (app, output, _) = with_sound_for(model);
    let mut harness = window(app, crate::OPENING_SIZE.x, theme);
    harness.run();
    let label = "Track 1 step 1: rest";
    harness.get_by_label(label).focus();
    output.borrow_mut().transport = Transport::Playing;
    harness.run_steps(3);

    let step = harness.get_by_label(label).rect();
    let (_, boxes) = painted(&harness);
    let mark = |colour| {
        boxes
            .iter()
            .find(|b| b.fill == colour && step.contains_rect(b.rect))
    };
    let play = mark(theme::playhead_ring(theme).color).ok_or("no playhead")?;
    let focus =
        mark(harness.ctx.style_of(theme).visuals.selection.stroke.color).ok_or("no focus")?;
    assert_eq!(play.rect, step.with_max_y(step.top() + 2.0));
    assert_eq!(focus.rect, step.with_min_y(step.bottom() - 2.0));
    let rest = theme::step_look(theme, Instrument::Ride, syzygy_engine::Step::Rest);
    let dash = mark(rest.outline.color).ok_or("no rest")?.rect;
    assert_eq!(dash.center(), step.center());
    assert!(dash.is_positive() && dash.height() < step.height() * 0.5);
    Ok(())
}

#[test]
fn the_focus_of_a_wide_step_is_painted_over_its_tile() -> TestResult {
    let app = quiet_for(sixteenths(&[(Instrument::Ride, "Xxg.")]));
    let mut harness = window(app, crate::OPENING_SIZE.x, egui::Theme::Dark);
    harness.run();
    harness.get_by_label("Track 1 step 1: accent").focus();
    harness.run();
    let square = harness.get_by_label("Track 1 step 1: accent").rect();
    let (_, boxes) = painted(&harness);
    let top = boxes.iter().rev().find(|b| square.contains_rect(b.rect));
    let top = top.ok_or("nothing painted")?;
    let style = harness.ctx.style_of(egui::Theme::Dark);
    assert_eq!(top.stroke, style.visuals.selection.stroke);
    // Inside the tile, which has a gap around it.
    assert_eq!(top.rect, square.shrink(3.0));
    Ok(())
}

#[test]
fn tuplet_spacing_and_repeat_length_are_independent() -> TestResult {
    for number in ["tuplet steps", "tuplet beats"] {
        let mut model = sixteenths(&[(Instrument::Ride, "X...")]);
        syzygy_document::fixtures::row_mut(&mut model, 0)?.step = StepChoice::DEFAULT_TUPLET;
        let mut harness = small_window(model, crate::MIN_SIZE);
        let control = format!("Track 1 {number}");
        harness.get_by_label(&control).hover();
        harness.run_steps(8);
        harness.get_by_label("How far apart the steps are. The pattern length is set separately.");
        harness.get_by_label(&control).set_value_accesskit(7.0);
        harness.run();
        harness.get_by_label("Repeats after 4 steps");
        let spacing = row(&harness, 0)?.step;
        assert_ne!(spacing, StepChoice::DEFAULT_TUPLET);
        harness.get_by_label("Track 1 longer cell").click();
        harness.run();
        harness.get_by_label("Repeats after 5 steps");
        assert_eq!(row(&harness, 0)?.step, spacing);
    }
    Ok(())
}

#[test]
fn each_number_of_a_tuplet_has_its_own_word() -> TestResult {
    for (strokes, beats, words) in [
        (1, 3, ["step over", "beats"]),
        (3, 1, ["steps over", "beat"]),
        (5, 4, ["steps over", "beats"]),
    ] {
        let mut model = sixteenths(&[(Instrument::Ride, "X.")]);
        syzygy_document::fixtures::row_mut(&mut model, 0)?.step =
            StepChoice::Tuplet { strokes, beats };
        let harness = small_window(model, crate::MIN_SIZE);
        for label in words.into_iter().chain(["Repeats after 2 steps"]) {
            harness.get_by_label(label);
        }
    }
    Ok(())
}

#[test]
fn a_one_step_tuplet_and_a_one_step_cell_both_use_the_singular() -> TestResult {
    let mut model = sixteenths(&[(Instrument::Ride, "X")]);
    syzygy_document::fixtures::row_mut(&mut model, 0)?.step = StepChoice::Tuplet {
        strokes: 1,
        beats: 1,
    };
    let harness = small_window(model, crate::MIN_SIZE);
    for label in ["step over", "beat", "Repeats after 1 step"] {
        harness.get_by_label(label);
    }
    Ok(())
}

#[test]
fn a_clipped_step_is_painted_once_focus_scrolls_it_into_view() -> TestResult {
    let mut model = sixteenths(&[(Instrument::Ride, &"X".repeat(MAX_CELL_LEN))]);
    syzygy_document::fixtures::row_mut(&mut model, 0)?.step = StepChoice::Quarter;
    let mut harness = small_window(model, crate::MIN_SIZE);
    let last = format!("Track 1 step {MAX_CELL_LEN}: accent");
    let drawn = |h: &Harness<'static, DrumApp>, label: &str| {
        let square = h.get_by_label(label).rect();
        painted(h).1.iter().any(|b| {
            square.contains_rect(b.rect)
                && b.rect.contains(square.center())
                && b.fill != egui::Color32::TRANSPARENT
        })
    };
    assert!(drawn(&harness, "Track 1 step 1: accent"));
    assert!(!drawn(&harness, &last));
    super::test_support::glide(&harness, 0.75);
    harness.get_by_label(&last).focus();
    harness.run();
    assert!(in_sight(&harness, &last));
    assert!(drawn(&harness, &last));
    assert!(!drawn(&harness, "Track 1 step 1: accent"));
    Ok(())
}

#[test]
fn editing_the_pattern_moves_a_missing_conflict_back_to_the_last_remaining_one() {
    let model = sixteenths(&[
        (Instrument::Ride, "X...X...X..."),
        (Instrument::Snare, "X..."),
        (Instrument::Tom, "X..."),
    ]);
    let mut harness = tall(quiet_for(model));
    harness.get_by_label("Previous conflict").click();
    harness.run();
    harness.get_by_label("Beat 3 · Tracks 1, 2, 3 need more than two hands");
    harness.state_mut().model.set_notation(0, "X...X...");
    harness.run();
    harness.get_by_label("2 of 2");
    harness.get_by_label("Beat 2 · Tracks 1, 2, 3 need more than two hands");
}

#[test]
fn only_conflicting_hands_get_diamonds_in_the_window() -> TestResult {
    fn diamonds(shape: &egui::Shape, ink: egui::Color32) -> usize {
        match shape {
            egui::Shape::Vec(children) => children.iter().map(|s| diamonds(s, ink)).sum(),
            egui::Shape::Path(path)
                if path.closed && path.fill == ink && path.points.len() == 4 =>
            {
                1
            }
            _ => 0,
        }
    }
    let mut model = sixteenths(&[
        (Instrument::Ride, "X"),
        (Instrument::HiHat, "X"),
        (Instrument::Kick, "X"),
    ]);
    for index in 0..2 {
        syzygy_document::fixtures::row_mut(&mut model, index)?.limb =
            Some(syzygy_engine::Limb::RightHand);
    }
    let mut harness = tall(quiet_for(model));
    let ink = theme::palette(egui::Theme::Dark).warn;
    let count = |h: &Harness<'static, DrumApp>| {
        h.output()
            .shapes
            .iter()
            .map(|clipped| diamonds(&clipped.shape, ink))
            .sum::<usize>()
    };
    assert_eq!(count(&harness), 2);
    syzygy_document::fixtures::row_mut(&mut harness.state_mut().model, 1)?.limb = None;
    harness.run();
    assert_eq!(count(&harness), 0);
    Ok(())
}

#[test]
fn undoing_a_stick_hat_never_turns_a_right_hand_choice_into_a_right_foot() -> TestResult {
    let mut model = four_tracks();
    model.set_sound(1, SoundChoice::builtin(9));
    let mut harness = tall(quiet_for(model));
    for label in ["Track 2 sound", "Hi-hat · Bow · Open", "Track 2 limb"] {
        harness.get_by_label(label).click();
        harness.run();
    }
    let old = delayed_click(harness.get_by_label("Right hand"));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(row(&harness, 1)?.sound_label(), "Pedal · Chick");
    assert_eq!(row(&harness, 1)?.limb, None);
    harness.event(old);
    harness.run();
    assert_eq!(row(&harness, 1)?.limb, None);
    harness.get_by_label("Right foot").click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 1)?.limb, Some(syzygy_engine::Limb::RightFoot));
    Ok(())
}

#[test]
fn undoing_an_instrument_change_never_turns_a_rimshot_into_a_ride_bell() -> TestResult {
    let mut harness = tall(quiet_for(four_tracks()));
    for label in ["Track 1 instrument", "Snare", "Track 1 sound"] {
        harness.get_by_label(label).click();
        harness.run();
    }
    let old = delayed_click(harness.get_by_label("Snare · Rimshot"));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Bow · Bright");
    harness.event(old);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Bow · Bright");
    harness
        .get_by_label("Ride · Bell · Clear")
        .click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Bell · Clear");
    Ok(())
}

#[test]
fn the_reason_limbs_cannot_be_checked_receives_keyboard_focus() {
    let mut harness = tall(quiet_for(four_tracks()));
    harness.get_by_label("Track 1 own tempo").click();
    harness.run();
    harness.get_by_label("Limbs not checked").focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    let reason = OverviewState::OwnTempo.summary();
    assert!(harness.get_by_label(&reason).accesskit_node().is_focused());
}

#[test]
fn the_playhead_surrounds_a_quintuplet_hit_and_leaves_a_rest_short() -> TestResult {
    use syzygy_engine::Step;
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        for (symbol, name, step) in [
            ("X", "accent", Step::Accent),
            ("g", "ghost", Step::Ghost),
            (".", "rest", Step::Rest),
        ] {
            let text = format!("{symbol}X...");
            let mut model = sixteenths(&[(Instrument::Ride, &text)]);
            syzygy_document::fixtures::row_mut(&mut model, 0)?.step = StepChoice::Tuplet {
                strokes: 5,
                beats: 1,
            };
            let (app, output, _) = with_sound_for(model);
            let mut harness = window(app, crate::OPENING_SIZE.x, theme);
            harness.run();
            output.borrow_mut().transport = Transport::Playing;
            harness.run_steps(3);
            let (_, boxes) = painted(&harness);
            let square = harness
                .get_by_label(&format!("Track 1 step 1: {name}"))
                .rect();
            let ring = theme::playhead_ring(theme);
            let outline = boxes
                .iter()
                .find(|b| square.contains(b.rect.center()) && b.stroke == ring);
            if step == Step::Rest {
                assert!(outline.is_none());
                assert!(boxes.iter().any(|b| b.fill == ring.color
                    && square.contains_rect(b.rect)
                    && b.rect.bottom() < square.center().y));
            } else {
                let outline = outline.ok_or("no ring around the quintuplet hit")?;
                assert_eq!(outline.stroke_kind, egui::StrokeKind::Outside);
                assert!(
                    square
                        .expand(0.01)
                        .contains_rect(outline.rect.expand(ring.width))
                );
                let ink = theme::step_look(theme, Instrument::Ride, step).fill;
                assert!(
                    boxes
                        .iter()
                        .any(|b| b.rect == outline.rect && b.fill == ink)
                );
            }
        }
    }
    Ok(())
}

#[test]
fn the_hat_slash_follows_the_written_strokes_in_both_themes() -> TestResult {
    use syzygy_document::fixtures::row_mut;
    use syzygy_document::instrument::kit::Kit;
    use syzygy_engine::Articulation::{HatBowOpen, HatPedal};

    let mut model = sixteenths(&[(Instrument::HiHat, "XX"), (Instrument::HiHat, "X.")]);
    for (index, stroke) in [HatBowOpen, HatPedal].into_iter().enumerate() {
        let preset = Kit::shipped().preset(stroke).ok_or("no hi-hat stroke")?;
        model.set_sound(index, SoundChoice::builtin(preset.variant()));
    }
    model.make_instrument(0, &|_| false);
    let width = crate::MIN_SIZE.x;
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let mut harness = window(quiet_for(model.clone()), width, theme);
        harness.set_size(egui::vec2(width, 1500.0));
        let marks = |h: &Harness<'static, DrumApp>| {
            lines_of(
                h,
                syzygy_export::look::SLASH_WIDTH,
                theme::palette(theme).text,
            )
            .into_iter()
            .filter(|line| {
                (line.to.x - line.from.x - 7.0).abs() < 0.01
                    && (line.from.y - line.to.y - 7.0).abs() < 0.01
            })
            .count()
        };
        for (muted, solo, volume) in [
            (false, false, 100),
            (true, false, 100),
            (false, true, 100),
            (false, false, 0),
        ] {
            let model = &mut harness.state_mut().model;
            row_mut(model, 0)?.solo = solo;
            let pedal = row_mut(model, 1)?;
            pedal.muted = muted;
            pedal.strip.volume = Volume::clamped(volume);
            harness.run();
            harness.get_by_label_contains("A slash marks");
            assert_eq!(marks(&harness), 1);
        }
        harness.state_mut().model.set_notation(1, "..");
        harness.run();
        assert!(harness.query_by_label_contains("A slash marks").is_none());
        assert_eq!(marks(&harness), 0);
    }
    Ok(())
}

#[test]
fn the_swing_playhead_waits_for_the_published_grid() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = four_tracks();
    model.rows.truncate(1);
    model.set_notation(0, "X...");
    let row = model.rows.first_mut().ok_or("row")?;
    row.step = StepChoice::Eighth;
    let swing = Swing::Eighth(SwingAmount::new(75).ok_or("amount")?);
    row.swing = Some(swing);
    let output = fake::output();
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = 0.6;
        state.cells = vec![fake::cell(row)];
        state.steps = vec![syzygy_engine::StepDuration::EIGHTH.swung(swing)];
    }
    let mut harness = tall(with_model(fake::host([Ok(Rc::clone(&output))]), model));
    let ring = theme::playhead_ring(egui::Theme::Dark);
    let lines = |h: &Harness<'static, DrumApp>| lines_of(h, ring.width, ring.color);
    let check = |harness: &Harness<'static, DrumApp>, name: &str| {
        let target = harness.get_by_label(name).rect();
        let (_, boxes) = painted(harness);
        assert!(
            boxes
                .iter()
                .any(|b| b.stroke == theme::playhead_ring(egui::Theme::Dark)
                    && target.contains(b.rect.center())),
            "{name}"
        );
    };
    harness.run();
    let first = "Track 1 step 1: accent";
    check(&harness, first);
    assert_eq!(lines(&harness).len(), 1);
    output.borrow_mut().queue = fake::Queue::Full(100);
    harness
        .state_mut()
        .model
        .rows
        .first_mut()
        .ok_or("row")?
        .step = StepChoice::Tuplet {
        strokes: 4,
        beats: 1,
    };
    harness.run();
    check(&harness, first);
    assert!(lines(&harness).is_empty());
    output.borrow_mut().queue = fake::Queue::Open;
    harness.run();
    check(&harness, first);
    assert!(lines(&harness).is_empty());
    output.borrow_mut().steps = vec![syzygy_engine::StepDuration::SIXTEENTH];
    harness.run();
    check(&harness, "Track 1 step 3: rest");
    assert_eq!(lines(&harness).len(), 1);
    Ok(())
}

#[test]
fn swing_meets_a_triplet_in_the_window_only_at_the_exact_ratio() -> TestResult {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = sixteenths(&[(Instrument::Kick, ".X"), (Instrument::Kick, "..X")]);
    model.rows.first_mut().ok_or("eighth")?.step = StepChoice::Eighth;
    model.rows.last_mut().ok_or("triplet")?.step = StepChoice::EighthTriplet;
    model.swing = Swing::Eighth(SwingAmount::TRIPLET);
    let mut harness = tall(quiet_for(model));
    assert_eq!(meeting_rings(&harness).len(), 2);
    assert_eq!(
        harness.state().overview.limb_notice(),
        Some("1 limb conflict")
    );
    harness.state_mut().model.swing = Swing::Eighth(SwingAmount::new(67).ok_or("amount")?);
    harness.run();
    assert_eq!(meeting_rings(&harness), [] as [egui::Rect; 0]);
    assert_eq!(harness.state().overview.limb_notice(), None);
    Ok(())
}

#[test]
fn the_overview_waits_for_the_audible_cell_to_match_the_sheet() -> TestResult {
    let model = sixteenths(&[(Instrument::Kick, "X..."), (Instrument::Snare, "X...")]);
    let (app, output, _) = with_sound_for(model);
    let mut harness = tall(app);
    let ring = theme::playhead_ring(egui::Theme::Dark);
    let lines = |h: &Harness<'static, DrumApp>| lines_of(h, ring.width, ring.color);
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = 1.01;
        state.cells = harness.state().model.rows.iter().map(fake::cell).collect();
        state.steps = vec![syzygy_engine::StepDuration::SIXTEENTH; 2];
    }
    harness.run();
    assert_eq!(lines(&harness).len(), 1);
    harness.get_by_label("Track 2 longer cell").click();
    harness.run();
    assert_eq!(row(&harness, 1)?.cell.len().get(), 5);
    assert!(lines(&harness).is_empty());
    output.borrow_mut().cells = harness.state().model.rows.iter().map(fake::cell).collect();
    harness.run();
    assert_eq!(lines(&harness).len(), 1);

    // Rejoining the master enables the sheet before the old clock
    // reaches the listener. Even matching tempos can be out of phase.
    let master = output.borrow().tempo;
    let id = fake::cell(row(&harness, 1)?).0;
    for (tempo, shifted, visible) in [
        (Tempo::new(240)?, vec![], false),
        (master, vec![id], false),
        (master, vec![], true),
    ] {
        output.borrow_mut().track_tempos = vec![master, tempo];
        output.borrow_mut().shifted = shifted;
        harness.run();
        assert_eq!(lines(&harness).len(), usize::from(visible));
    }
    Ok(())
}

#[test]
fn an_old_click_on_a_disabled_reset_cannot_flatten_a_new_equalizer_setting() -> TestResult {
    let mut h = dark();
    h.get_by_label("Track 1 equalizer").click_accesskit();
    h.run();
    for (reset, slider) in [
        ("Reset master equalizer", "Master equalizer mid"),
        ("Reset track 1 equalizer", "Track 1 equalizer mid"),
    ] {
        assert!(is_off(&h, reset));
        let old = delayed_click(h.get_by_label(reset));
        h.get_by_label(slider).set_value_accesskit(12.0);
        h.run();
        assert!(!is_off(&h, reset));
        let edited = h.state().model.clone();
        h.event(old);
        h.run();
        assert_eq!(h.state().model, edited, "{reset}");
        h.get_by_label(reset).click_accesskit();
        h.run();
        assert!(h.state().model.master.eq.is_flat());
        assert!(row(&h, 0)?.strip.eq.is_flat());
    }
    Ok(())
}

#[test]
fn disabled_add_buttons_stay_retired_when_a_track_is_removed() {
    let mut model = four_tracks();
    while model.add_row().is_some() {}
    let mut h = window(quiet_for(model), 1000.0, egui::Theme::Dark);
    h.run();
    let stale = ["Add track", "New instrument"].map(|label| delayed_click(h.get_by_label(label)));
    h.get_by_label("Remove track 1").click_accesskit();
    h.run();
    for click in stale {
        h.event(click);
        h.run();
        assert_eq!(h.state().model.rows.len(), MAX_TRACKS - 1);
        assert!(!egui::Popup::is_any_open(&h.ctx));
    }
}

#[test]
fn actions_behind_quit_cannot_move_or_close_the_overview() -> TestResult {
    let (mut h, menu, _, _) = with_menu();
    h.set_size(egui::vec2(1000., 1800.));
    h.state_mut().model = syzygy_document::model::Model::default();
    h.state_mut().model.set_sound(1, SoundChoice::builtin(2));
    h.run();
    let heading = h.state().overview.summary().to_owned();
    let first = "Beat 2 · Tracks 1, 2, 3 need more than two hands";
    h.get_by_label(first);
    menu.send(MenuAction::Quit)?;
    h.run();
    let stale = ["Next conflict", heading.as_str()].map(|label| {
        let control = h.get_by_label(label);
        assert!(control.accesskit_node().is_disabled());
        delayed_click(control)
    });
    h.get_by_label("Cancel").click_accesskit();
    h.run();
    for click in stale {
        h.event(click);
        h.run();
        h.get_by_label(first);
    }
    h.get_by_label("Next conflict").click_accesskit();
    h.run();
    let second = "Beat 8 · Tracks 1, 2, 3 need more than two hands";
    h.get_by_label(second);
    menu.send(MenuAction::Quit)?;
    h.run();
    h.get_by_label(second);
    h.get_by_label("Cancel").click_accesskit();
    h.run();
    h.get_by_label(second);
    h.get_by_label(&heading).click_accesskit();
    h.run();
    assert!(h.query_by_label("Next conflict").is_none());
    menu.send(MenuAction::Quit)?;
    h.run();
    assert!(h.query_by_label("Next conflict").is_none());
    h.get_by_label("Cancel").click_accesskit();
    h.run();
    assert!(h.query_by_label("Next conflict").is_none());
    Ok(())
}

#[test]
fn follow_playback_keeps_the_audible_line_in_view_through_the_repeat() {
    for size in [crate::MIN_SIZE, crate::OPENING_SIZE] {
        for theme in theme::THEMES {
            let mut model = three_lines();
            model.set_notation(3, "X........");
            let (app, output, _) = with_sound_for(model);
            let mut h = window(app, size.x, theme);
            h.set_size(size);
            super::test_support::glide(&h, 0.75);
            h.run_steps(3);
            output.borrow_mut().transport = Transport::Playing;
            output.borrow_mut().latency = Some(std::time::Duration::from_millis(120));
            output.borrow_mut().position = 125.5;
            h.run_steps(3);
            let visible = |h: &Harness<'static, DrumApp>| {
                h.output().shapes.iter().any(|clip|matches!(&clip.shape,
                    egui::Shape::LineSegment {points:[a,b],stroke} if *stroke==theme::playhead_ring(theme)
                    && clip.clip_rect.contains(*a) && clip.clip_rect.contains(*b)))
            };
            assert!(!visible(&h));
            h.get_by_label_contains("Realigns every").click();
            h.run_steps(6);
            assert!(in_sight(&h, "Follow playback"));
            h.get_by_label("Follow playback").click();
            h.run_steps(4);
            assert!(h.state().follow);
            assert!(visible(&h), "{size:?} {theme:?} last line");
            let top =
                |h: &Harness<'static, DrumApp>| h.get_by_label("Follow playback").rect().top();
            let last = top(&h);
            // The renderer has crossed the boundary but the listener has not.
            output.borrow_mut().position = 126.05;
            h.run_steps(4);
            assert!((top(&h) - last).abs() < 0.1);
            output.borrow_mut().position = 126.4;
            h.run_steps(3);
            assert!(visible(&h), "{size:?} {theme:?} first line");
            assert!(top(&h) > last, "{size:?} {theme:?}, {last}, {}", top(&h));
            let first = top(&h);
            output.borrow_mut().position = 126.5;
            h.run_steps(4);
            assert!((top(&h) - first).abs() < 0.1);
            h.hover_at(egui::pos2(480.0, 400.0));
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0., 900.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Wheel,
            });
            h.run_steps(8);
            assert!(!h.state().follow);
            output.borrow_mut().position = 251.5;
            h.run_steps(4);
            assert!(!visible(&h));
            h.get_by_label("Follow playback").click_accesskit();
            h.run_steps(4);
            assert!(visible(&h));
            h.get_by_label("Track 1 handle").focus();
            h.run_steps(6);
            assert!(!h.state().follow);
            assert!(in_sight(&h, "Track 1 handle"));
        }
    }
}

#[test]
fn follow_playback_is_a_view_choice_that_cannot_cross_documents() {
    let (app, _, _) = with_sound_for(three_lines());
    let mut h = tall(app);
    let stale = delayed_click(h.get_by_label("Follow playback"));
    h.get_by_label("Follow playback").click();
    h.run_steps(3);
    assert!(h.state().follow);
    assert!(is_off(&h, "Undo"));
    h.get_by_label("Follow playback").click();
    h.run_steps(3);
    assert!(!h.state().follow);
    h.get_by_label("Follow playback").click_accesskit();
    h.run_steps(3);
    assert!(h.state().follow);
    let next = three_lines();
    h.state_mut().replace_pattern(
        next.clone(),
        syzygy_document::save_point::SavePoint::Untitled(next),
    );
    h.run_steps(3);
    assert!(!h.state().follow);
    h.event(stale);
    h.run_steps(3);
    assert!(!h.state().follow);
    h.get_by_label("Follow playback").click_accesskit();
    h.run_steps(3);
    assert!(h.state().follow);
    h.get_by_label_contains("Overview: ").click_accesskit();
    h.run_steps(3);
    assert!(!h.state().follow);
}

#[test]
fn follow_playback_yields_to_a_visible_editor_but_not_to_scrolling_over_the_transport() {
    let (app, output, _) = with_sound_for(three_lines());
    let mut h = tall(app);
    h.get_by_label("Follow playback").click_accesskit();
    h.run_steps(3);
    h.get_by_label("Play").hover();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0., -50.),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    h.run_steps(3);
    assert!(h.state().follow);
    h.get_by_label("Track 1 notation").focus();
    h.run_steps(2);
    assert!(!h.state().follow);
    h.set_size(crate::OPENING_SIZE);
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().position = 41.5;
    h.event(egui::Event::Text("x".into()));
    h.run_steps(5);
    assert!(in_sight(&h, "Track 1 notation"));
    assert!(
        h.get_by_label("Track 1 notation")
            .accesskit_node()
            .is_focused()
    );
}

#[test]
fn a_click_in_the_scrollbar_trough_stops_follow_playback() {
    let (app, output, _) = with_sound_for(three_lines());
    let mut h = window(app, crate::MIN_SIZE.x, egui::Theme::Dark);
    h.set_size(crate::MIN_SIZE);
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().position = 41.5;
    h.run_steps(3);
    h.get_by_label("Follow playback").click_accesskit();
    h.run_steps(4);
    assert!(h.state().follow);
    let bar = h.get_by(|node| node.role() == egui::Role::ScrollBar).rect();
    let point = egui::pos2(bar.center().x, bar.top() + 3.0);
    h.hover_at(point);
    h.step();
    for down in [true, false] {
        h.event(super::test_support::mouse_button(point, down));
        h.step();
    }
    h.run_steps(4);
    assert!(!h.state().follow);
    assert!(in_sight(&h, "Track 1 handle"));
}

#[test]
fn follow_playback_leaves_the_conflict_controls_in_reach_of_the_keyboard() {
    let mut model = syzygy_document::model::Model::default();
    model.set_sound(1, SoundChoice::builtin(2));
    let (app, output, _) = with_sound_for(model);
    let mut h = window(app, crate::OPENING_SIZE.x, egui::Theme::Dark);
    h.set_size(crate::OPENING_SIZE);
    h.run_steps(3);
    h.get_by_label_contains("Realigns every").click();
    h.run_steps(6);
    h.get_by_label("Follow playback").click_accesskit();
    h.run_steps(3);
    assert!(h.state().follow);
    assert!(in_sight(&h, "Next conflict"));
    h.get_by_label("Next conflict").focus();
    h.run_steps(2);
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().position = 41.5;
    h.run_steps(5);
    assert!(in_sight(&h, "Next conflict"));
    assert!(!h.state().follow);
}
