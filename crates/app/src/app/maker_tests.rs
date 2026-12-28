//! Making instruments in the window, operated like a user would.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy::notice::Level;
use syzygy::theme::instrument_accent;
use syzygy_audio::MAX_TRACKS;
use syzygy_document::arrangement::Snapshot;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_document::instrument::shelf::Shelf;
use syzygy_document::instrument::{MadeInstrument, Name, Tint};
use syzygy_document::model::{Model, SoundChoice};
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use super::test_support::{
    delayed_click, quiet_for, sound_text, status_text, with_model, with_sound_for, write_wav,
};
use super::ui_tests::{in_sight, row, window};
use crate::fake;
use crate::host::FileRequest;
use crate::menu::MenuAction;
use crate::{MIN_SIZE, OPENING_SIZE};
use syzygy_document::fixtures::{four_tracks, row_mut, shaker, shared_ride};

type TestResult = Result<(), Box<dyn Error>>;

fn shown(app: DrumApp) -> Harness<'static, DrumApp> {
    let mut harness = window(app, 1100.0, egui::Theme::Dark);
    harness.set_size(egui::vec2(1100.0, 1200.0));
    harness.run();
    harness
}

/// An app that keeps its own files, such as the list of instruments, in `folder`.
fn app_in(folder: &Path, model: Model) -> DrumApp {
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(folder.to_owned());
    with_model(host, model)
}

/// Clicks what is called `label`.
fn click(harness: &mut Harness<'static, DrumApp>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

fn together(harness: &mut Harness<'static, DrumApp>, buttons: [&str; 2]) {
    // As a screen reader can do it: both are there when the next frame begins.
    for button in buttons {
        let press = delayed_click(harness.get_by_label(button));
        harness.input_mut().events.push(press);
    }
    harness.run();
}

/// Opens the instrument list of the track with this number and clicks on an entry.
fn choose(harness: &mut Harness<'static, DrumApp>, track: usize, entry: &str) {
    click(harness, &format!("Track {track} instrument"));
    click(harness, entry);
}

fn status<'a>(harness: &'a Harness<'static, DrumApp>) -> Option<(&'a str, bool)> {
    let status = harness.state().shown()?;
    Some((status.text.as_str(), status.level == Level::Error))
}

#[test]
fn a_track_gets_an_instrument_of_its_own_and_undo_takes_it_back() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    choose(&mut harness, 1, "Make my own Ride…");
    let made = row(&harness, 0)?.instrument.made().cloned();
    assert_eq!(made.ok_or("not made")?.name.as_str(), "My Ride");

    // The section is open, and what is changed there is the track's.
    click(&mut harness, "Track 1 colour brown");
    let made = row(&harness, 0)?.instrument.made().cloned();
    assert_eq!(made.ok_or("not made")?.tint, Tint::Brown);

    let ctx = harness.ctx.clone();
    let undo = |harness: &mut Harness<'static, DrumApp>| {
        let app = harness.state_mut();
        app.perform(MenuAction::Undo, &ctx, Instant::now());
        harness.run();
    };
    undo(&mut harness);
    let made = row(&harness, 0)?.instrument.made().cloned();
    assert_eq!(made.ok_or("not made")?.tint, Tint::Sand);
    undo(&mut harness);
    assert_eq!(harness.state().model, four_tracks());
    // An instrument of the kit has nothing to change.
    assert!(harness.query_by_label("Track 1 instrument name").is_none());
    Ok(())
}

#[test]
fn the_section_closes_and_opens_again() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(quiet_for(model.clone()));
    assert!(harness.query_by_label("Track 2 instrument name").is_none());
    click(&mut harness, "Track 2 edit the instrument");
    assert!(harness.query_by_label("Track 2 instrument name").is_some());
    click(&mut harness, "Track 2 done with the instrument");
    assert!(harness.query_by_label("Track 2 instrument name").is_none());
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn a_press_on_the_previous_family_cannot_load_an_unrelated_preset() {
    let mut harness = shown(quiet_for(four_tracks()));
    click(&mut harness, "New instrument");
    together(&mut harness, ["Ride presets", "Kick · Deep"]);
    assert_eq!(harness.state().model.rows.len(), 4);
    click(&mut harness, "Ride · Bow · Bright");
    let before = harness.state().model.clone();
    click(&mut harness, "Track 5 load preset");
    together(&mut harness, ["Kick presets", "Ride · Bow · Dark"]);
    assert_eq!(harness.state().model, before);
    click(&mut harness, "Kick · Punchy");
    assert_ne!(harness.state().model, before);
}

#[test]
fn the_kit_and_a_custom_instrument_of_the_same_name_are_distinct() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mine = Arc::new(MadeInstrument {
        name: Name::new("Ride")?,
        ..shaker()?
    });
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    shelf.keep(&mine)?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 2, "Ride · Saved");
    assert_eq!(row(&harness, 1)?.instrument.made(), Some(&mine));
    choose(&mut harness, 3, "Ride · Track 2");
    assert_eq!(row(&harness, 2)?.instrument.made(), Some(&mine));
    choose(&mut harness, 3, "Ride");
    assert_eq!(row(&harness, 2)?.instrument, Instrument::Ride);
    Ok(())
}

#[test]
fn a_changed_instrument_is_heard() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let (app, output, _) = with_sound_for(model);
    let mut harness = shown(app);
    output.borrow_mut().calls.clear();
    click(&mut harness, "Track 1 edit the instrument");
    // Its colour is not heard, but where a knob stands is.
    click(&mut harness, "Track 1 load preset");
    click(&mut harness, "Tom presets");
    click(&mut harness, "Tom · High · Centre");
    let calls = output.borrow().calls.clone();
    let last = calls.iter().rev().find_map(fake::Call::arrangement);
    let arrangement = last.ok_or("no arrangement was sent")?;
    let expected = row(&harness, 0)?
        .instrument
        .sounds()
        .get(0)
        .design
        .sounds(44_100);
    assert_eq!(arrangement.sound(0), Some(&expected));
    Ok(())
}

#[test]
fn an_instrument_is_kept_for_other_patterns_until_it_is_removed() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 4, "Make my own Kick…");
    click(&mut harness, "Track 4 save to my instruments");
    assert_eq!(
        status(&harness),
        Some(("My Kick is saved in my instruments", false))
    );
    // It is on the list as it is, until it changes.
    let replace = "Track 4 replace my kick in my instruments";
    assert!(harness.query_by_label(replace).is_none());
    click(&mut harness, "Track 4 colour forest");
    click(&mut harness, replace);

    // Another start of the app, with another pattern.
    let mut next = shown(app_in(folder.path(), four_tracks()));
    choose(&mut next, 2, "My Kick");
    let chosen = row(&next, 1)?.instrument.made().ok_or("not chosen")?;
    assert_eq!(Some(chosen), row(&harness, 3)?.instrument.made());
    assert_eq!(chosen.tint, Tint::Forest);

    click(&mut next, "Track 2 edit the instrument");
    click(&mut next, "Track 2 remove from my instruments");
    assert_eq!(
        status(&next),
        Some(("My Kick is no longer in my instruments", false))
    );
    // The track still plays it.
    assert!(row(&next, 1)?.instrument.made().is_some());
    let file = folder.path().join("instruments.json");
    assert_eq!(Shelf::open(Some(file)).0.own(), []);
    Ok(())
}

#[test]
fn a_list_of_instruments_that_cannot_be_read_is_reported_and_kept() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    std::fs::write(&file, "precious")?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    let (text, is_error) = status(&harness).ok_or("no status")?;
    assert!(
        is_error && text.contains("Move instruments.json aside and start Syzygy again"),
        "{text}"
    );
    choose(&mut harness, 1, "Make my own Ride…");
    let button = harness.get_by_label("Track 1 save to my instruments");
    assert!(button.accesskit_node().is_disabled());
    assert_eq!(std::fs::read_to_string(&file)?, "precious");
    Ok(())
}

#[test]
fn a_button_for_a_list_that_cannot_be_read_says_why_it_is_grey() -> TestResult {
    let folder = tempfile::tempdir()?;
    std::fs::write(folder.path().join("instruments.json"), "broken")?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 1, "Make my own Ride…");
    harness
        .get_by_label("Track 1 save to my instruments")
        .hover();
    // The help waits a moment before it shows.
    harness.run_steps(8);
    harness.get_by_label_contains("cannot be read or written");
    Ok(())
}

#[test]
fn a_failure_to_keep_an_instrument_is_told() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 1, "Make my own Ride…");
    // Broken since the app started.
    std::fs::write(folder.path().join("instruments.json"), "broken")?;
    click(&mut harness, "Track 1 save to my instruments");
    let (text, is_error) = status(&harness).ok_or("no status")?;
    assert!(
        is_error && text.contains("not a list of instruments"),
        "{text}"
    );
    Ok(())
}

#[test]
fn a_wav_file_of_the_track_is_said_to_hide_the_instrument() -> TestResult {
    let mut model = four_tracks();
    let first = row_mut(&mut model, 0)?;
    first.set_instrument(Arc::new(shaker()?));
    first.sound = SoundChoice::file("/kick.wav".into());
    let mut harness = shown(quiet_for(model));
    let hides = "This track plays a WAV file of its own. Choose a sound to hear the instrument.";
    click(&mut harness, "Track 1 edit the instrument");
    assert!(harness.query_by_label(hides).is_some());
    click(&mut harness, "Track 1 sound Dry");
    assert!(harness.query_by_label(hides).is_none());
    Ok(())
}

#[test]
fn the_menu_adds_a_track_with_a_new_instrument_while_there_is_room() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.perform(
        MenuAction::NewInstrument(Preset::first(Instrument::Snare)),
        &ctx,
        Instant::now(),
    );
    harness.run();
    assert!(row(&harness, 4)?.instrument.made().is_some());
    assert!(harness.query_by_label("Track 5 instrument name").is_some());

    let app = harness.state_mut();
    for _ in 0..=MAX_TRACKS {
        app.perform(
            MenuAction::NewInstrument(Preset::first(Instrument::Snare)),
            &ctx,
            Instant::now(),
        );
    }
    assert_eq!(app.model.rows.len(), MAX_TRACKS);
    let notice = harness.state().shown().ok_or("no status")?;
    assert_eq!(notice.level, Level::Warning);
    assert!(notice.text.contains("no room"), "{}", notice.text);
    Ok(())
}

#[test]
fn an_instrument_is_listed_once_where_it_is_found_first() -> TestResult {
    let folder = tempfile::tempdir()?;
    let made = Arc::new(shaker()?);
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    shelf.keep(&made)?;
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(made);
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 2 instrument");
    assert!(harness.query_by_label("In this pattern").is_some());
    assert!(harness.query_by_label("My instruments").is_none());
    click(&mut harness, "Shaker");
    assert_eq!(row(&harness, 0)?.instrument, row(&harness, 1)?.instrument);
    assert_ne!(row(&harness, 1)?.instrument, Instrument::HiHat);
    Ok(())
}

#[test]
fn a_refused_replace_requires_a_fresh_press_for_the_other_windows_version() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 4, "Make my own Kick…");
    click(&mut harness, "Track 4 save to my instruments");
    click(&mut harness, "Track 4 colour forest");
    let label = "Track 4 replace my kick in my instruments";
    let stale = delayed_click(harness.get_by_label(label));

    let mut second = Shelf::open(Some(file.clone())).0;
    let mut theirs = Arc::clone(second.own().first().ok_or("no saved Kick")?);
    Arc::make_mut(&mut theirs).tint = Tint::Brown;
    second.keep(&theirs)?;
    let latest = std::fs::read(&file)?;
    click(&mut harness, label);
    let (text, is_error) = status(&harness).ok_or("no warning")?;
    assert!(is_error && text.contains("changed elsewhere"), "{text}");
    assert_eq!(std::fs::read(&file)?, latest);
    harness.event(stale);
    harness.run();
    assert_eq!(std::fs::read(&file)?, latest);
    click(&mut harness, label);
    let saved = Shelf::open(Some(file)).0;
    assert_eq!(saved.own().first().ok_or("lost Kick")?.tint, Tint::Forest);
    Ok(())
}

#[test]
fn an_instrument_of_the_same_name_is_only_replaced_by_a_button_that_says_so() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    let mine = Arc::new(shaker()?);
    Shelf::open(Some(file.clone())).0.keep(&mine)?;
    // A friend's pattern has a different one on two tracks.
    let theirs = Arc::new(MadeInstrument {
        tint: Tint::Brown,
        ..shaker()?
    });
    let mut model = four_tracks();
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&theirs));
    }
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 1 edit the instrument");
    let replace = "Track 1 replace shaker in my instruments";
    let remove = "Track 1 remove from my instruments";
    assert!(harness.query_by_label(replace).is_some());
    // This would take away the other one.
    assert!(harness.query_by_label(remove).is_none());

    // Both are kept, and the pattern has the new name wherever it plays it.
    click(&mut harness, "Track 1 save as shaker 2");
    let renamed = row(&harness, 0)?.instrument.made().cloned();
    let renamed = renamed.ok_or("not made")?;
    assert_eq!(renamed.name.as_str(), "Shaker 2");
    assert_eq!(renamed.tint, Tint::Brown);
    assert_eq!(row(&harness, 2)?.instrument.made(), Some(&renamed));
    assert_eq!(Shelf::open(Some(file)).0.own(), [mine, renamed]);
    assert_eq!(
        status(&harness),
        Some(("Shaker 2 is saved in my instruments", false))
    );
    assert!(harness.query_by_label(remove).is_some());
    Ok(())
}

#[test]
fn two_instruments_do_not_become_one_while_a_name_is_typed() -> TestResult {
    let mut model = four_tracks();
    for (index, name) in [(0, "Egg"), (1, "Egg 2")] {
        let made = MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        };
        row_mut(&mut model, index)?.set_instrument(Arc::new(made));
    }
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 2 edit the instrument");
    harness.get_by_label("Track 2 instrument name").focus();
    harness.run();
    harness.key_press(egui::Key::End);
    for _ in 0..2 {
        harness.key_press(egui::Key::Backspace);
        harness.run();
    }
    // What is left is the name of the other one, which is said and does not count.
    let refused = "another instrument of this pattern is called Egg";
    assert!(harness.query_by_label_contains(refused).is_some());
    assert_eq!(row(&harness, 1)?.instrument.name(), "Egg 2");
    harness
        .get_by_label("Track 2 instrument name")
        .type_text(" B");
    harness.run();
    let names: Vec<_> = (0..2)
        .map(|index| Ok(row(&harness, index)?.instrument.name().to_owned()))
        .collect::<Result<_, Box<dyn Error>>>()?;
    assert_eq!(names, ["Egg", "Egg B"]);
    Ok(())
}

/// A window of the size that the app opens with, or of the smallest one.
fn sized(model: Model, size: egui::Vec2) -> Harness<'static, DrumApp> {
    let mut harness = window(quiet_for(model), size.x, egui::Theme::Dark);
    harness.set_size(size);
    harness.run();
    harness
}

#[test]
fn a_panel_that_is_opened_is_scrolled_to() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 3)?.set_instrument(Arc::new(shaker()?));
    let mut harness = sized(model, OPENING_SIZE);
    click(&mut harness, "Track 4 edit the instrument");
    assert!(in_sight(&harness, "Track 4 handle"));
    assert!(in_sight(&harness, "Track 4 done with the instrument"));
    Ok(())
}

/// Adds an instrument as the menu bar does.
fn add_instrument(harness: &mut Harness<'static, DrumApp>, start: Instrument) {
    let ctx = harness.ctx.clone();
    let action = MenuAction::NewInstrument(Preset::first(start));
    harness.state_mut().perform(action, &ctx, Instant::now());
    harness.run();
}

#[test]
fn a_new_instrument_is_scrolled_to() {
    let mut harness = sized(four_tracks(), OPENING_SIZE);
    add_instrument(&mut harness, Instrument::Snare);
    let screen = harness.ctx.content_rect();
    assert!(in_sight(&harness, "Track 5 instrument name"));
    assert!(in_sight(&harness, "Track 5 done with the instrument"));
    // Only once: the user can scroll away from it.
    let before = harness.get_by_label("Track 5 instrument name").rect();
    harness.hover_at(screen.center());
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 300.0),
        phase: egui::TouchPhase::Move,
        modifiers: egui::Modifiers::NONE,
        source: egui::MouseWheelSource::Wheel,
    });
    // What comes under the pointer may show its help, which takes a few frames.
    harness.run_steps(8);
    let after = harness.get_by_label("Track 5 instrument name").rect();
    assert!(after.top() > before.top() + 100.0, "{before} {after}");
}

#[test]
fn a_new_instrument_that_does_not_fit_is_shown_from_its_top() {
    let mut harness = sized(four_tracks(), MIN_SIZE);
    add_instrument(&mut harness, Instrument::Tom);
    assert!(in_sight(&harness, "Track 5 handle"));
    assert!(!in_sight(&harness, "Track 5 done with the instrument"));
}

#[test]
fn a_colour_change_on_another_track_does_not_cancel_loading_a_wav() -> TestResult {
    let mut model = four_tracks();
    let shared = Arc::new(shaker()?);
    for index in [0, 1] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&shared));
    }
    let host = fake::host([]);
    let mut harness = shown(with_model(host.clone(), model));
    click(&mut harness, "Track 2 edit the instrument");
    click(&mut harness, "Track 1 sound");
    together(&mut harness, ["Load WAV…", "Track 2 colour forest"]);
    assert_eq!(
        row(&harness, 0)?
            .instrument
            .made()
            .ok_or("lost shaker")?
            .tint,
        Tint::Forest
    );
    assert_eq!(host.borrow().asked, [FileRequest::LoadSound]);
    Ok(())
}

#[test]
fn undo_cannot_redirect_a_wav_to_a_different_stroke_on_the_same_track() -> TestResult {
    let host = fake::host([]);
    let mut harness = shown(with_model(host.clone(), four_tracks()));
    click(&mut harness, "Track 1 sound");
    click(&mut harness, "Ride · Bell · Ping");
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
    click(&mut harness, "Track 1 sound");
    together(&mut harness, ["Undo", "Load WAV…"]);
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    assert_eq!(host.borrow().asked, []);
    Ok(())
}

fn two_shakers(folder: &Path) -> Result<(DrumApp, Shelf), Box<dyn Error>> {
    let (mut shelf, _) = Shelf::open(Some(folder.join("instruments.json")));
    let mut model = four_tracks();
    for name in ["Egg", "Pod"] {
        let made = Arc::new(MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        });
        if name == "Egg" {
            row_mut(&mut model, 0)?.set_instrument(Arc::clone(&made));
        }
        shelf.keep(&made)?;
    }
    Ok((app_in(folder, model), shelf))
}

#[test]
fn namesakes_show_their_first_track_and_rejoin_the_right_sound_after_a_move() -> TestResult {
    let mut model = four_tracks();
    let first = Arc::new(shaker()?);
    let mut second = shaker()?;
    second.sounds.get_mut(0).key = Instrument::Ride.key();
    let second = Arc::new(second);
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&first));
    row_mut(&mut model, 2)?.set_instrument(Arc::clone(&second));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 2 instrument");
    harness.get_by_label("Shaker · Track 3");
    click(&mut harness, "Shaker · Track 1");
    assert_eq!(row(&harness, 1)?.instrument.made(), Some(&first));
    harness.state_mut().model.move_row(2, 0);
    harness.run();
    click(&mut harness, "Track 4 instrument");
    harness.get_by_label("Shaker · Track 2");
    assert!(harness.query_by_label("Shaker · Track 3").is_none());
    click(&mut harness, "Shaker · Track 1");
    let chosen = row(&harness, 3)?.instrument.made().ok_or("lost shaker")?;
    assert!(Arc::ptr_eq(chosen, &second));
    click(&mut harness, "Track 4 edit the instrument");
    click(&mut harness, "Track 4 colour forest");
    assert_eq!(
        row(&harness, 0)?
            .instrument
            .made()
            .ok_or("lost linked shaker")?
            .tint,
        Tint::Forest
    );
    assert_eq!(row(&harness, 1)?.instrument.made(), Some(&first));
    Ok(())
}

#[test]
fn an_edit_for_the_previous_instrument_does_not_change_the_new_one_or_its_other_tracks()
-> TestResult {
    let mut model = four_tracks();
    for (place, name) in ["Egg", "Pod"].into_iter().enumerate() {
        let mut made = shaker()?;
        made.name = Name::new(name)?;
        made.sounds.add_like(0);
        row_mut(&mut model, place)?.set_instrument(Arc::new(made));
    }
    let pod = row_mut(&mut model, 1)?.instrument.clone();
    for stale in [
        "remove the sound",
        "duplicate sound",
        "colour forest",
        "sound Dry 2",
    ] {
        let mut harness = shown(quiet_for(model.clone()));
        click(&mut harness, "Track 1 edit the instrument");
        click(&mut harness, "Track 1 instrument");
        together(&mut harness, ["Pod", &format!("Track 1 {stale}")]);
        for place in [0, 1] {
            let track = row(&harness, place)?;
            assert_eq!(track.instrument, pod, "{stale} on track {}", place + 1);
            assert_eq!(track.sound.variant, 0, "{stale}");
        }
    }
    Ok(())
}

#[test]
fn choosing_another_sound_cannot_redirect_a_duplicate() -> TestResult {
    let mut model = four_tracks();
    let mut made = shaker()?;
    made.sounds.add_like(0);
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 sound");
    together(&mut harness, ["Dry 2", "Track 1 duplicate sound"]);
    assert_eq!(sound_names(&harness, 0)?, ["Dry", "Dry 2"]);
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 2");
    Ok(())
}

#[test]
fn choosing_another_shaker_cannot_replace_the_saved_one_in_the_same_frame() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    let mut shelf = Shelf::open(Some(file.clone())).0;
    shelf.keep(&shaker()?)?;
    let mut model = four_tracks();
    for (index, tint) in [Tint::Brown, Tint::Forest].into_iter().enumerate() {
        row_mut(&mut model, index)?.set_instrument(Arc::new(MadeInstrument { tint, ..shaker()? }));
    }
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 instrument");
    together(
        &mut harness,
        [
            "Shaker · Track 2",
            "Track 1 replace shaker in my instruments",
        ],
    );
    assert_eq!(
        row(&harness, 0)?
            .instrument
            .made()
            .ok_or("not a shaker")?
            .tint,
        Tint::Forest
    );
    assert_eq!(Shelf::open(Some(file)).0.own(), shelf.own());
    Ok(())
}

#[test]
fn a_sound_loaded_from_the_shelf_keeps_edits_separate_from_the_pattern_copy() -> TestResult {
    let folder = tempfile::tempdir()?;
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(folder.path().to_owned());
    let mut harness = shown(with_model(host.clone(), four_tracks()));
    choose(&mut harness, 1, "Make my own Ride…");
    click(&mut harness, "Track 1 save to my instruments");
    harness
        .get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some("Track 1 stick")
        })
        .set_value_accesskit(0.51);
    harness.run();
    click(&mut harness, "Track 1 done with the instrument");
    click(&mut harness, "Track 2 instrument");
    harness.get_by_label("My Ride · Track 1");
    harness.get_by_label("My Ride · Saved").click_accesskit();
    harness.run();
    let played = row(&harness, 0)?
        .instrument
        .made()
        .ok_or("no changed ride")?;
    let saved = row(&harness, 1)?.instrument.made().ok_or("no saved ride")?;
    assert_eq!(played.tint, saved.tint);
    assert_ne!(played.sounds.get(0).design, saved.sounds.get(0).design);
    assert_ne!(played.sounds.id(0), saved.sounds.id(0));
    let saved = Arc::clone(saved);
    choose(&mut harness, 2, "My Ride · Track 1");
    click(&mut harness, "Track 2 sound");
    together(&mut harness, ["Undo", "Load WAV…"]);
    assert_eq!(row(&harness, 1)?.instrument.made(), Some(&saved));
    assert_eq!(host.borrow().asked, []);
    Ok(())
}

#[test]
fn choosing_another_instrument_cannot_redirect_a_removal_to_it() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (app, shelf) = two_shakers(folder.path())?;
    let mut harness = shown(app);
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 instrument");
    together(&mut harness, ["Pod", "Track 1 remove from my instruments"]);
    assert_eq!(row(&harness, 0)?.instrument.name(), "Pod");
    let (reopened, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    assert_eq!(reopened.own(), shelf.own());
    Ok(())
}

#[test]
fn undo_cannot_redirect_save_as_to_an_identical_instrument() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    Shelf::open(Some(file.clone())).0.keep(&shaker()?)?;
    let original = std::fs::read(&file)?;
    let mut model = four_tracks();
    for index in [0, 1] {
        let made = MadeInstrument {
            tint: Tint::Brown,
            ..shaker()?
        };
        row_mut(&mut model, index)?.set_instrument(Arc::new(made));
    }
    let mut harness = shown(app_in(folder.path(), model.clone()));
    choose(&mut harness, 1, "Shaker · Track 2");
    click(&mut harness, "Track 1 edit the instrument");
    together(&mut harness, ["Undo", "Track 1 save as shaker 2"]);
    assert_eq!(harness.state().model, model);
    assert_eq!(std::fs::read(file)?, original);
    Ok(())
}

#[test]
fn undo_cannot_redirect_removal_to_another_instrument_on_the_same_track() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (app, shelf) = two_shakers(folder.path())?;
    let mut harness = shown(app);
    choose(&mut harness, 1, "Pod");
    click(&mut harness, "Track 1 edit the instrument");
    assert_eq!(row(&harness, 0)?.instrument.name(), "Pod");
    together(&mut harness, ["Undo", "Track 1 remove from my instruments"]);
    assert_eq!(row(&harness, 0)?.instrument.name(), "Egg");
    assert!(
        harness
            .state()
            .shown()
            .ok_or("no warning")?
            .text
            .contains("list of instruments")
    );
    let (reopened, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    assert_eq!(reopened.own(), shelf.own());
    Ok(())
}

#[test]
fn saving_an_instrument_is_about_its_track_when_one_above_it_goes_in_the_same_frame() -> TestResult
{
    let folder = tempfile::tempdir()?;
    let mut model = four_tracks();
    for (index, name) in [(1, "Egg"), (2, "Pod")] {
        let made = MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        };
        row_mut(&mut model, index)?.set_instrument(Arc::new(made));
    }
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 2 edit the instrument");
    together(
        &mut harness,
        ["Track 2 save to my instruments", "Remove track 1"],
    );
    assert_eq!(harness.state().model.rows.len(), 3);
    let kept = harness.state().shelf.own();
    let kept: Vec<_> = kept.iter().map(|made| made.name.as_str()).collect();
    assert_eq!(kept, ["Egg"]);
    Ok(())
}

#[test]
fn making_one_of_its_own_is_in_sight_however_many_instruments_there_are() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    for number in 0..30 {
        shelf.keep(&MadeInstrument {
            name: Name::new(&format!("Shaker {number}"))?,
            ..shaker()?
        })?;
    }
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 1 instrument");
    let list = harness.get_by_label("Kick").rect();
    let place = harness.get_by_label("Make a copy of Shaker…").rect();
    // The list is that high before it scrolls.
    assert!(place.bottom() < list.top() + 420.0, "{place}");
    click(&mut harness, "Make a copy of Shaker…");
    assert!(harness.query_by_label("Track 1 instrument name").is_some());
    Ok(())
}

#[test]
fn a_held_arrow_key_on_a_slider_is_one_change_and_one_step_to_undo() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    let start = harness.state().model.clone();
    for slider in ["Track 1 stick", "Track 1 volume"] {
        harness
            .get_by(|node| {
                node.role() == egui::Role::Slider && node.label().as_deref() == Some(slider)
            })
            .focus();
        harness.run();
        for _ in 0..20 {
            harness.key_press(egui::Key::ArrowLeft);
            harness.step();
        }
        for _ in 0..3 {
            harness.step();
        }
    }
    let after = harness.state().model.clone();
    click(&mut harness, "Undo");
    let between = harness.state().model.clone();
    assert_eq!(between.made_instruments(), after.made_instruments());
    assert_ne!(between, after);
    assert_ne!(between.made_instruments(), start.made_instruments());
    click(&mut harness, "Undo");
    assert_eq!(harness.state().model, start);
    assert!(!harness.state().history.can_undo());
    Ok(())
}

#[test]
fn an_instrument_that_could_not_be_kept_under_a_new_name_has_its_old_one() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    Shelf::open(Some(file.clone())).0.keep(&shaker()?)?;
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(MadeInstrument {
        tint: Tint::Brown,
        ..shaker()?
    }));
    let mut harness = shown(app_in(folder.path(), model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    std::fs::write(&file, "broken by something else")?;
    click(&mut harness, "Track 1 save as shaker 2");
    assert_eq!(status(&harness).map(|(_, is_error)| is_error), Some(true));
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn two_instruments_of_one_name_can_be_told_apart_and_chosen() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mine = Arc::new(shaker()?);
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    shelf.keep(&mine)?;
    let theirs = Arc::new(MadeInstrument {
        tint: Tint::Brown,
        ..shaker()?
    });
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&theirs));
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 2 instrument");
    // One in the pattern, one in the user's own list, each with its own dot.
    for (name, tint) in [
        ("Shaker · Track 1", theirs.tint),
        ("Shaker · Saved", mine.tint),
    ] {
        let colour = instrument_accent(tint, egui::Theme::Dark);
        harness.get_by_label(name).scroll_to_me();
        harness.run();
        let entry = harness.get_by_label(name).rect();
        let has_dot = harness.output().shapes.iter().any(|clipped| {
            matches!(&clipped.shape, egui::Shape::Circle(circle)
                if circle.fill == colour && entry.contains(circle.center))
        });
        assert!(has_dot, "{entry}");
    }
    assert!(harness.query_by_label("Shaker").is_none());
    harness.get_by_label("Shaker · Saved").click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 1)?.instrument.made(), Some(&mine));
    assert_eq!(row(&harness, 0)?.instrument.made(), Some(&theirs));
    Ok(())
}

#[test]
fn choosing_an_identical_instrument_links_the_tracks_and_undo_separates_them() -> TestResult {
    use egui::accesskit::Toggled;

    let mut model = four_tracks();
    for index in [0, 1] {
        let mut made = shaker()?;
        made.sounds.add_like(0).ok_or("no second sound")?;
        row_mut(&mut model, index)?.set_instrument(Arc::new(made));
    }
    model.set_sound(1, SoundChoice::builtin(1));
    let mut harness = shown(quiet_for(model));
    assert!(!harness.state().is_edited());
    click(&mut harness, "Track 2 instrument");
    let chosen = |label| harness.get_by_label(label).accesskit_node().toggled();
    assert_eq!(chosen("Shaker · Track 2"), Some(Toggled::True));
    assert_eq!(chosen("Shaker · Track 1"), Some(Toggled::False));
    harness.get_by_label("Shaker · Track 1").click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 1)?.sound.variant, 1);
    assert!(harness.state().is_edited());
    assert_eq!(harness.state().model.made_instruments().len(), 1);
    click(&mut harness, "Undo");
    assert!(!harness.state().is_edited());
    assert_eq!(harness.state().model.made_instruments().len(), 2);
    click(&mut harness, "Redo");
    assert_eq!(harness.state().model.made_instruments().len(), 1);
    Ok(())
}

#[test]
fn a_slider_moved_by_a_screen_reader_is_one_step_to_undo() {
    let mut harness = shown(quiet_for(four_tracks()));
    let start = harness.state().model.clone();
    let (target_node, target_tree) = harness
        .get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some("Track 1 volume")
        })
        .accesskit_node()
        .locate();
    for _ in 0..5 {
        harness.event(egui::Event::AccessKitActionRequest(
            egui::accesskit::ActionRequest {
                action: egui::accesskit::Action::Decrement,
                target_node,
                target_tree,
                data: None,
            },
        ));
        harness.run();
    }
    assert_ne!(harness.state().model, start);
    click(&mut harness, "Undo");
    assert_eq!(harness.state().model, start);
}

#[test]
fn an_instrument_that_equals_another_for_a_moment_stays_its_own() -> TestResult {
    let mut model = four_tracks();
    for (index, tint) in [(0, Tint::Sand), (1, Tint::Brown)] {
        let made = MadeInstrument { tint, ..shaker()? };
        row_mut(&mut model, index)?.set_instrument(Arc::new(made));
    }
    let edit = |model: &mut Model, row: usize, tint: Tint| -> TestResult {
        let before = model.made_of(row).ok_or("not made")?;
        let now = MadeInstrument { tint, ..shaker()? };
        model.edit_instrument(row, &before, &now);
        Ok(())
    };
    edit(&mut model, 0, Tint::Brown)?;
    assert_eq!(
        model.rows.first().map(|row| &row.instrument),
        model.rows.get(1).map(|row| &row.instrument)
    );
    edit(&mut model, 0, Tint::Sand)?;
    let tints: Vec<_> = model
        .rows
        .iter()
        .filter_map(|row| row.instrument.made().map(|made| made.tint))
        .collect();
    assert_eq!(tints, [Tint::Sand, Tint::Brown]);
    Ok(())
}

#[test]
fn tracks_that_shared_an_instrument_share_it_after_the_file_is_opened() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("groove.json");
    let mut model = four_tracks();
    let made = Arc::new(shaker()?);
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&made));
    }
    syzygy_document::storage::save(&path, &model)?;
    let mut opened = syzygy_document::storage::load(&path)?;
    let brown = MadeInstrument {
        tint: Tint::Brown,
        ..shaker()?
    };
    opened.edit_instrument(2, &shaker()?, &brown);
    for index in [0, 2] {
        let made = opened.rows.get(index).and_then(|row| row.instrument.made());
        assert_eq!(made.map(Arc::as_ref), Some(&brown));
    }
    Ok(())
}

#[test]
fn a_wav_file_of_the_track_is_a_sound_of_its_new_instrument() -> TestResult {
    let mut model = four_tracks();
    let file = SoundChoice::file("/sounds/clap.wav".into());
    row_mut(&mut model, 0)?.sound = file.clone();
    let mut harness = shown(quiet_for(model));
    choose(&mut harness, 1, "Make my own Ride…");
    assert_eq!(row(&harness, 0)?.sound_label(), "clap");
    assert!(harness.query_by_label("Plays clap.wav").is_some());
    click(&mut harness, "Undo");
    assert_eq!(row(&harness, 0)?.sound, file);
    Ok(())
}

/// The names of the sounds of the track with this index.
fn sound_names(
    harness: &Harness<'static, DrumApp>,
    index: usize,
) -> Result<Vec<String>, Box<dyn Error>> {
    let names = row(harness, index)?.instrument.sounds().names();
    Ok(names.into_iter().map(str::to_owned).collect())
}

fn undo(harness: &mut Harness<'static, DrumApp>) {
    click(harness, "Undo");
}

#[test]
fn simultaneous_removals_only_take_the_sounds_that_were_on_screen() -> TestResult {
    for (second, kept) in [(0, vec!["Dry 2", "Dry 3"]), (1, vec!["Dry 3"])] {
        let mut model = four_tracks();
        let mut made = shaker()?;
        made.sounds.add_like(0);
        made.sounds.add_like(0);
        let shared = Arc::new(made);
        for index in [0, 1] {
            row_mut(&mut model, index)?.set_instrument(Arc::clone(&shared));
        }
        model.set_sound(1, SoundChoice::builtin(second));
        let mut harness = shown(quiet_for(model.clone()));
        click(&mut harness, "Track 1 edit the instrument");
        click(&mut harness, "Track 2 edit the instrument");
        together(
            &mut harness,
            ["Track 1 remove the sound", "Track 2 remove the sound"],
        );
        assert_eq!(sound_names(&harness, 0)?, kept);
        undo(&mut harness);
        assert_eq!(harness.state().model, model);
    }
    Ok(())
}

#[test]
fn simultaneous_removals_only_take_the_tracks_that_were_chosen() {
    let mut model = four_tracks();
    let mut harness = shown(quiet_for(model.clone()));
    together(&mut harness, ["Remove track 1", "Remove track 3"]);
    model.remove_row(2);
    model.remove_row(0);
    assert_eq!(harness.state().model, model);
}

#[test]
fn the_keyboard_follows_a_selected_sound_when_duplicate_changes_source() -> TestResult {
    let mut model = four_tracks();
    let mut made = shaker()?;
    made.sounds.add_like(0);
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    let name = "Track 1 sound Dry 2";
    harness.get_by_label(name).focus();
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 2");
    assert!(harness.get_by_label(name).accesskit_node().is_focused());
    Ok(())
}

#[test]
fn a_delayed_middle_sound_choice_does_not_select_its_neighbour() -> TestResult {
    let mut model = four_tracks();
    let mut made = shaker()?;
    made.sounds.add_like(0);
    made.sounds.add_like(0);
    let shared = Arc::new(made);
    for index in [0, 1] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&shared));
    }
    model.set_sound(1, SoundChoice::builtin(1));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 2 edit the instrument");
    let delayed = delayed_click(harness.get_by_label("Track 1 sound Dry 2"));
    click(&mut harness, "Track 2 remove the sound");
    assert_eq!(sound_names(&harness, 0)?, ["Dry", "Dry 3"]);
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry");
    harness.input_mut().events.push(delayed);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry");
    click(&mut harness, "Track 1 sound Dry 3");
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 3");
    Ok(())
}

#[test]
fn a_delayed_duplicate_does_not_copy_another_sound() -> TestResult {
    let mut model = four_tracks();
    let mut made = shaker()?;
    made.sounds.add_like(0);
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    let delayed = delayed_click(harness.get_by_label("Track 1 duplicate sound"));
    click(&mut harness, "Track 1 sound Dry 2");
    let before = harness.state().model.clone();
    harness.input_mut().events.push(delayed);
    harness.run();
    assert_eq!(sound_names(&harness, 0)?, ["Dry", "Dry 2"]);
    assert_eq!(harness.state().model, before);
    click(&mut harness, "Track 1 duplicate sound");
    assert_eq!(sound_names(&harness, 0)?.len(), 3);
    Ok(())
}

#[test]
fn a_delayed_made_sound_menu_press_cannot_select_a_different_slot() -> TestResult {
    let mut model = four_tracks();
    let mut made = shaker()?;
    made.sounds.add_like(0);
    made.sounds.add_like(0);
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 sound");
    let stale = delayed_click(harness.get_by_label("Dry 2"));
    click(&mut harness, "Dry 2");
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 remove the sound");
    click(&mut harness, "Track 1 sound Dry");
    click(&mut harness, "Track 1 sound");
    assert!(harness.query_by_label("Dry 3").is_some());
    harness.input_mut().events.push(stale);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry");
    click(&mut harness, "Dry 3");
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 3");
    Ok(())
}

#[test]
fn sounds_are_added_and_removed_in_the_window_and_undo_takes_each_back() -> TestResult {
    let mut model = four_tracks();
    let made = Arc::new(shaker()?);
    for index in [0, 1] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&made));
    }
    let mut harness = shown(quiet_for(model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 duplicate sound");
    assert_eq!(sound_names(&harness, 1)?, ["Dry", "Dry 2"]);
    // Each track of the instrument has its own choice.
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry 2");
    assert_eq!(row(&harness, 1)?.sound_label(), "Dry");
    let added = harness.state().model.clone();
    click(&mut harness, "Track 1 sound Dry");
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry");
    click(&mut harness, "Track 1 sound Dry 2");
    click(&mut harness, "Track 1 remove the sound");
    assert_eq!(sound_names(&harness, 0)?, ["Dry"]);
    assert_eq!(row(&harness, 0)?.sound_label(), "Dry");
    for _ in 0..3 {
        undo(&mut harness);
    }
    assert_eq!(harness.state().model, added);
    undo(&mut harness);
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn two_tracks_of_one_instrument_play_different_sounds_of_it() -> TestResult {
    let mut made = shaker()?;
    made.sounds.add_like(0);
    let tom = Kit::shipped().start(Instrument::Tom);
    made.sounds.get_mut(1).design = tom;
    let made = Arc::new(made);
    let mut model = four_tracks();
    for index in [0, 1] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&made));
    }
    model.set_sound(1, SoundChoice::builtin(1));
    let (app, output, _) = with_sound_for(model);
    let mut harness = shown(app);
    harness.run();
    let calls = output.borrow().calls.clone();
    let last = calls.iter().rev().find_map(fake::Call::arrangement);
    let arrangement = last.ok_or("no arrangement was sent")?;
    for index in [0, 1] {
        let sound = made.sounds.get(index).design.sounds(44_100);
        assert_eq!(arrangement.sound(index), Some(&sound), "{index}");
    }
    Ok(())
}

#[test]
fn a_loaded_wav_file_is_a_named_sound_and_is_stood_in_for_when_it_is_gone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = write_wav(folder.path(), "clap.wav")?;
    let mut model = four_tracks();
    let made = Arc::new(shaker()?);
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&made));
    let (mut app, _, _) = with_sound_for(model);
    app.set_custom_sound(0, path.clone());
    let row = app.model.rows.first().ok_or("no track")?;
    assert_eq!(row.instrument.sounds().names(), ["Dry", "clap"]);
    assert_eq!(row.sound, SoundChoice::builtin(1));
    let (heard, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), 44_100);
    assert_eq!(problems, Vec::new());
    assert_ne!(
        heard.sound(0),
        Some(&made.sounds.get(0).design.sounds(44_100))
    );
    // The same file again is the same sound.
    app.set_custom_sound(0, path.clone());
    let row = app.model.rows.first().ok_or("no track")?;
    assert_eq!(row.instrument.sounds().names(), ["Dry", "clap"]);

    // A kit track keeps it as a file of its own.
    app.set_custom_sound(1, path.clone());
    let row = app.model.rows.get(1).ok_or("no track")?;
    assert_eq!(row.sound, SoundChoice::file(path.clone()));

    std::fs::remove_file(&path)?;
    app.set_custom_sound(0, path.clone());
    let (heard, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), 44_100);
    assert_eq!(problems.len(), 1);
    assert_eq!(
        heard.sound(0),
        Some(&made.sounds.get(0).design.sounds(44_100))
    );
    app.send_changes();
    assert!(sound_text(&app)?.contains("clap.wav"));
    Ok(())
}

#[test]
fn a_full_instrument_takes_no_more_files_and_says_so() -> TestResult {
    let mut made = shaker()?;
    while made.sounds.add_like(0).is_some() {}
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut app = quiet_for(model.clone());
    app.set_custom_sound(0, "/sounds/clap.wav".into());
    assert_eq!(app.model, model);
    let notice = app.shown().ok_or("no status")?;
    assert_eq!(notice.level, Level::Warning);
    assert_eq!(
        notice.text,
        "Did not load clap.wav: an instrument has at most 16 sounds"
    );
    Ok(())
}

#[test]
fn what_stands_in_for_a_file_is_sent_when_it_changes() -> TestResult {
    let mut made = shaker()?;
    made.sounds.add_file("/nowhere/clap.wav".into(), 0);
    made.sounds.add_like(1);
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made.clone()));
    model.set_sound(0, SoundChoice::builtin(1));
    let (mut app, output, _) = with_sound_for(model);
    app.send_changes();
    // Another design behind the same file.
    let before = made.clone();
    made.sounds.get_mut(1).design = Kit::shipped().start(Instrument::Tom);
    app.model.edit_instrument(0, &before, &made);
    output.borrow_mut().calls.clear();
    app.send_changes();
    let calls = output.borrow().calls.clone();
    let last = calls.iter().rev().find_map(fake::Call::arrangement);
    let sound = made.sounds.get(1).design.sounds(44_100);
    assert_eq!(last.ok_or("nothing was sent")?.sound(0), Some(&sound));
    Ok(())
}

#[test]
fn a_new_name_is_free_in_the_pattern_and_in_the_list_of_the_user() -> TestResult {
    let folder = tempfile::tempdir()?;
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    for name in ["Shaker", "My Ride"] {
        shelf.keep(&MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        })?;
    }
    let mut model = four_tracks();
    for (index, name) in [(0, "Shaker"), (1, "Shaker 2")] {
        row_mut(&mut model, index)?.set_instrument(Arc::new(MadeInstrument {
            name: Name::new(name)?,
            tint: Tint::Brown,
            ..shaker()?
        }));
    }
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 1 edit the instrument");
    harness.get_by_label("Track 1 save as shaker 3");

    // A new instrument is called after what it starts from.
    let ctx = harness.ctx.clone();
    let mut app = app_in(folder.path(), four_tracks());
    app.perform(
        MenuAction::NewInstrument(Preset::first(Instrument::Ride)),
        &ctx,
        Instant::now(),
    );
    let added = app.model.rows.last().ok_or("no track")?;
    assert_eq!(added.instrument.name(), "My Ride 2");
    Ok(())
}

#[test]
fn turning_a_stick_hat_into_a_pedal_releases_the_hand_on_all_its_tracks() -> TestResult {
    use syzygy_engine::Limb::{LeftHand, RightHand};
    let mut model = four_tracks();
    model.make_instrument(1, &|_| false);
    let hat = model.made_of(1).ok_or("no hat")?;
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&hat));
    row_mut(&mut model, 0)?.limb = Some(LeftHand);
    row_mut(&mut model, 1)?.limb = Some(RightHand);
    let mut harness = shown(quiet_for(model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 playing technique");
    click(&mut harness, "Hi-hat · Pedal");
    for index in [0, 1] {
        let track = row(&harness, index)?;
        assert_eq!(track.limb, None);
        assert_eq!(track.selected_sound().key.number(), 44);
        assert_eq!(track.selected_sound().design, hat.sounds.get(0).design);
    }
    undo(&mut harness);
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn add_from_kit_leaves_the_other_ride_on_the_bow() -> TestResult {
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let bow = model.made_of(0).ok_or("no ride")?;
    row_mut(&mut model, 1)?.set_instrument(Arc::clone(&bow));
    let mut harness = shown(quiet_for(model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 add from kit");
    click(&mut harness, "Ride · Bell · Ping");
    let added = harness.state().model.clone();
    assert_eq!(sound_names(&harness, 0)?, ["Bright", "Ping"]);
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
    assert_eq!(row(&harness, 1)?.selected_sound(), bow.sounds.get(0));
    assert_eq!(added.made_instruments().len(), 1);
    click(&mut harness, "Undo");
    assert_eq!(harness.state().model, model);
    click(&mut harness, "Redo");
    assert_eq!(harness.state().model, added);
    Ok(())
}

#[test]
fn a_new_instrument_and_a_replacement_can_use_any_kit_sound() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    click(&mut harness, "New instrument");
    click(&mut harness, "Ride presets");
    click(&mut harness, "Ride · Bow · Dark");
    let created = harness.state().model.clone();
    let ride = created.made_of(4).ok_or("no new instrument")?;
    assert_eq!(ride.name.as_str(), "My Ride");
    assert_eq!(ride.sounds.names(), ["Dark"]);
    assert_eq!(
        ride.sounds.get(0).design,
        Kit::shipped().sounds(Instrument::Ride).get(1).design
    );
    assert_eq!(ride.sounds.get(0).key.number(), 51);

    click(&mut harness, "Track 5 load preset");
    click(&mut harness, "Ride presets");
    click(&mut harness, "Ride · Bell · Ping");
    let changed = harness.state().model.clone();
    let bell = changed.made_of(4).ok_or("instrument lost")?;
    assert_eq!(bell.name, ride.name);
    assert_eq!(bell.sounds.names(), ["Ping"]);
    assert_eq!(
        bell.sounds.get(0).design,
        Kit::shipped().sounds(Instrument::Ride).get(5).design
    );
    assert_eq!(bell.sounds.get(0).key.number(), 53);
    click(&mut harness, "Undo");
    assert_eq!(harness.state().model, created);
    click(&mut harness, "Redo");
    assert_eq!(harness.state().model, changed);
    Ok(())
}

#[test]
fn the_new_instrument_list_adds_a_track_and_opens_its_panel() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    click(&mut harness, "New instrument");
    for instrument in Instrument::ALL {
        click(&mut harness, &format!("{instrument} presets"));
        for sound in Kit::shipped().sounds(instrument).iter() {
            let label = sound.kit_label();
            harness.get_by_label(&format!("{instrument} · {label}"));
        }
    }
    click(&mut harness, "Snare presets");
    click(&mut harness, "Snare · Centre · Crack");
    let added = row(&harness, 4)?;
    assert_eq!(added.instrument.name(), "My Snare");
    assert_eq!(added.instrument.sounds().names(), ["Crack"]);
    assert!(harness.query_by_label("Track 5 instrument name").is_some());
    click(&mut harness, "Undo");
    assert_eq!(harness.state().model, four_tracks());
    Ok(())
}

#[test]
fn a_full_pattern_says_why_no_track_can_be_added() {
    let mut model = four_tracks();
    while model.add_row().is_some() {}
    for button in ["Add track", "New instrument"] {
        let mut harness = shown(quiet_for(model.clone()));
        harness.get_by_label(button).scroll_to_me();
        harness.run();
        harness.get_by_label(button).hover();
        // The help waits a moment before it shows.
        harness.run_steps(8);
        let help = "A pattern has at most 16 tracks";
        assert!(harness.query_by_label(help).is_some(), "{button}");
    }
}

#[test]
fn a_track_of_a_made_instrument_has_a_button_for_its_panel() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(quiet_for(model.clone()));
    assert!(
        harness
            .query_by_label("Track 1 edit the instrument")
            .is_none()
    );
    let pressed = |harness: &Harness<'static, DrumApp>| {
        let button = harness.get_by_label("Track 2 edit the instrument");
        button.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    };
    assert!(!pressed(&harness));
    click(&mut harness, "Track 2 edit the instrument");
    assert!(pressed(&harness));
    assert!(harness.query_by_label("Track 2 instrument name").is_some());
    click(&mut harness, "Track 2 edit the instrument");
    assert!(!pressed(&harness));
    assert!(harness.query_by_label("Track 2 instrument name").is_none());
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn the_instrument_list_offers_an_instrument_of_ones_own() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 instrument");
    assert!(harness.query_by_label("Make my own Ride…").is_some());
    harness.key_press(egui::Key::Escape);
    harness.run();
    choose(&mut harness, 2, "Make a copy of Shaker…");
    assert_eq!(row(&harness, 1)?.instrument.name(), "Shaker 2");
    assert!(harness.query_by_label("Track 2 instrument name").is_some());
    Ok(())
}

#[test]
fn the_panel_says_where_the_instrument_is_saved() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let mut harness = shown(app_in(folder.path(), model));
    click(&mut harness, "Track 1 edit the instrument");
    let says =
        |harness: &Harness<'static, DrumApp>, text: &str| harness.query_by_label(text).is_some();
    assert!(says(&harness, "Part of this pattern"));
    click(&mut harness, "Track 1 save to my instruments");
    assert!(says(&harness, "In my instruments"));
    assert_eq!(
        status(&harness),
        Some(("Shaker is saved in my instruments", false))
    );
    click(&mut harness, "Track 1 colour brown");
    assert!(says(
        &harness,
        "A different Shaker is saved in my instruments"
    ));
    click(&mut harness, "Track 1 replace shaker in my instruments");
    click(&mut harness, "Track 1 remove from my instruments");
    assert_eq!(
        status(&harness),
        Some(("Shaker is no longer in my instruments", false))
    );
    Ok(())
}

#[test]
fn replacing_a_saved_instrument_retires_both_old_remove_and_replace() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 4, "Make my own Kick…");
    click(&mut harness, "Track 4 save to my instruments");
    let remove = "Track 4 remove from my instruments";
    let replace = "Track 4 replace my kick in my instruments";
    let old_remove = delayed_click(harness.get_by_label(remove));
    click(&mut harness, "Track 4 colour forest");
    let old_replace = delayed_click(harness.get_by_label(replace));
    click(&mut harness, replace);
    let latest = std::fs::read(&file)?;
    harness.event(old_remove);
    harness.run();
    assert_eq!(std::fs::read(&file)?, latest);
    click(&mut harness, "Track 4 colour brown");
    harness.event(old_replace);
    harness.run();
    assert_eq!(std::fs::read(&file)?, latest);
    click(&mut harness, replace);
    let saved = Shelf::open(Some(file)).0;
    assert_eq!(saved.own().first().ok_or("lost Kick")?.tint, Tint::Brown);
    Ok(())
}

#[test]
fn make_my_own_does_not_copy_the_bow_after_undoing_the_bell() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    for label in ["Track 1 sound", "Ride · Bell · Clear", "Track 1 instrument"] {
        click(&mut harness, label);
    }
    let old = delayed_click(harness.get_by_label("Make my own Ride…"));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(row(&harness, 0)?.sound_label(), "Bow · Bright");
    harness.event(old);
    harness.run();
    assert!(row(&harness, 0)?.instrument.made().is_none());
    click(&mut harness, "Make my own Ride…");
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    assert!(row(&harness, 0)?.instrument.made().is_some());
    Ok(())
}

#[test]
fn undo_does_not_redirect_a_wav_to_another_midi_note() -> TestResult {
    let host = fake::host([]);
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let mut harness = shown(with_model(host.clone(), model));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 MIDI export note");
    harness.get_by_label("56 Cowbell").click_accesskit();
    harness.run();
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 56);
    click(&mut harness, "Track 1 sound");
    together(&mut harness, ["Undo", "Load WAV…"]);
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    assert_eq!(host.borrow().asked, []);
    click(&mut harness, "Track 1 sound");
    click(&mut harness, "Load WAV…");
    assert_eq!(host.borrow().asked, [FileRequest::LoadSound]);
    Ok(())
}

#[test]
fn a_delayed_wav_press_cannot_target_a_different_preset_in_the_same_slot() -> TestResult {
    let host = fake::host([]);
    let mut model = four_tracks();
    model.make_instrument(0, &|_| false);
    let mut harness = shown(with_model(host.clone(), model));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 load preset");
    click(&mut harness, "Ride · Bell · Ping");
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
    click(&mut harness, "Track 1 sound");
    let press = delayed_click(harness.get_by_label("Load WAV…"));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    harness.event(press);
    harness.run();
    assert_eq!(host.borrow().asked, []);
    click(&mut harness, "Load WAV…");
    assert_eq!(host.borrow().asked, [FileRequest::LoadSound]);
    Ok(())
}

#[test]
fn undo_cannot_turn_an_old_replace_into_an_unasked_for_sound() -> TestResult {
    let directory = tempfile::tempdir()?;
    let file = directory.path().join("instruments.json");
    let mut harness = shown(app_in(directory.path(), four_tracks()));
    choose(&mut harness, 1, "Make my own Ride…");
    click(&mut harness, "Track 1 save to my instruments");
    let saved = std::fs::read(&file)?;
    for preset in ["Ride · Bow · Dark", "Ride · Bell · Ping"] {
        click(&mut harness, "Track 1 load preset");
        click(&mut harness, preset);
    }
    let replace = "Track 1 replace my ride in my instruments";
    let stale = delayed_click(harness.get_by_label(replace));
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
    click(&mut harness, "Undo");
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    assert_eq!(row(&harness, 0)?.selected_sound().name.as_str(), "Dark");
    harness.event(stale);
    harness.run();
    let shelf = Shelf::open(Some(file.clone())).0;
    assert_eq!(
        shelf
            .own()
            .first()
            .ok_or("lost ride")?
            .sounds
            .get(0)
            .name
            .as_str(),
        "Bright"
    );
    assert_eq!(std::fs::read(&file)?, saved);
    click(&mut harness, replace);
    let shelf = Shelf::open(Some(file)).0;
    assert_eq!(
        shelf
            .own()
            .first()
            .ok_or("lost ride")?
            .sounds
            .get(0)
            .name
            .as_str(),
        "Dark"
    );
    Ok(())
}

#[test]
fn undoing_a_preset_expires_the_old_copy_duplicate_and_remove_buttons() -> TestResult {
    for action in [
        "Make a copy of My Ride…",
        "Track 1 duplicate sound",
        "Track 1 remove the sound",
    ] {
        let mut harness = shown(quiet_for(four_tracks()));
        choose(&mut harness, 1, "Make my own Ride…");
        click(&mut harness, "Track 1 duplicate sound");
        click(&mut harness, "Track 1 load preset");
        click(&mut harness, "Ride · Bell · Ping");
        assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
        if action.starts_with("Make") {
            click(&mut harness, "Track 1 instrument");
        }
        let old = delayed_click(harness.get_by_label(action));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
        let before = row(&harness, 0)?.clone();
        harness.event(old);
        harness.run();
        assert_eq!(row(&harness, 0)?, &before, "{action}");
        harness.get_by_label(action).click_accesskit();
        harness.run();
        assert_ne!(row(&harness, 0)?, &before, "{action}");
    }
    Ok(())
}

fn turn_ride_stick(harness: &Harness<'static, DrumApp>) -> egui::Event {
    use egui::accesskit::{Action, ActionData, ActionRequest};
    let (target_node, target_tree) = harness
        .get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some("Track 1 stick")
        })
        .accesskit_node()
        .locate();
    egui::Event::AccessKitActionRequest(ActionRequest {
        action: Action::SetValue,
        target_node,
        target_tree,
        data: Some(ActionData::NumericValue(0.51)),
    })
}

#[test]
fn a_shared_preset_keeps_the_other_panels_colour_change_but_retires_its_old_knobs() -> TestResult {
    let mut harness = shown(quiet_for(shared_ride(1)?));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 2 edit the instrument");
    click(&mut harness, "Track 2 load preset");
    let load = delayed_click(harness.get_by_label("Ride · Bell · Ping"));
    let tint = delayed_click(harness.get_by_label("Track 1 colour forest"));
    let turn = turn_ride_stick(&harness);
    harness.input_mut().events.extend([turn, tint, load]);
    harness.run();
    let made = harness.state().model.made_of(0).ok_or("lost Ride")?;
    assert_eq!(made.tint, Tint::Forest);
    let expected = Kit::shipped().sounds(Instrument::Ride).get(5);
    assert_eq!(made.sounds.get(0), expected);
    Ok(())
}

#[test]
fn a_ride_knob_cannot_change_the_new_preset_at_its_old_position() -> TestResult {
    for (family, variant, label) in [
        (Instrument::Kick, 0, "Kick · Deep"),
        (Instrument::Ride, 1, "Ride · Bow · Dark"),
    ] {
        let mut harness = shown(quiet_for(four_tracks()));
        choose(&mut harness, 1, "Make my own Ride…");
        let turn = turn_ride_stick(&harness);
        click(&mut harness, "Track 1 load preset");
        click(&mut harness, &format!("{family} presets"));
        let load = delayed_click(harness.get_by_label(label));
        harness.input_mut().events.extend([load, turn.clone()]);
        harness.run();
        let expected = Kit::shipped().sounds(family).get(variant);
        assert_eq!(
            row(&harness, 0)?.selected_sound().design,
            expected.design,
            "{label}"
        );
        harness.event(turn);
        harness.run();
        assert_eq!(
            row(&harness, 0)?.selected_sound().design,
            expected.design,
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn a_held_replace_does_not_follow_a_preset_into_the_next_frame() -> TestResult {
    use super::test_support::mouse_button;
    for target in [0, 1] {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut model = shared_ride(1)?;
        model.add_sound(0);
        model.set_sound(1, SoundChoice::builtin(target));
        let mut harness = shown(app_in(folder.path(), model));
        click(&mut harness, "Track 1 edit the instrument");
        click(&mut harness, "Track 1 save to my instruments");
        let saved = std::fs::read(&file)?;
        click(&mut harness, "Track 2 edit the instrument");
        click(&mut harness, "Track 1 colour forest");
        let replace = "Track 1 replace my ride in my instruments";
        click(&mut harness, "Track 2 load preset");
        let load = delayed_click(harness.get_by_label("Ride · Bell · Ping"));
        let pos = harness.get_by_label(replace).rect().center();
        harness.input_mut().events.extend([
            load,
            egui::Event::PointerMoved(pos),
            mouse_button(pos, true),
        ]);
        harness.step();
        assert_eq!(row(&harness, 1)?.selected_sound().key.number(), 53);
        harness.event(mouse_button(pos, false));
        harness.run();
        assert!(std::fs::read(&file)? == saved);
        click(&mut harness, replace);
        assert!(std::fs::read(&file)? != saved);
    }
    Ok(())
}

#[test]
fn a_shared_preset_retires_duplicate_and_remove_only_for_that_sound() -> TestResult {
    for (action, count) in [("duplicate sound", 3), ("remove the sound", 1)] {
        for target in [0, 1] {
            let mut model = shared_ride(1)?;
            model.add_sound(0);
            model.set_sound(0, SoundChoice::builtin(target));
            let mut harness = shown(quiet_for(model));
            click(&mut harness, "Track 1 edit the instrument");
            click(&mut harness, "Track 2 edit the instrument");
            click(&mut harness, "Track 2 load preset");
            let button = format!("Track 1 {action}");
            together(&mut harness, ["Ride · Bell · Ping", &button]);

            let sounds = sound_names(&harness, 0)?;
            assert_eq!(
                sounds.len(),
                if target == 0 { 2 } else { count },
                "{button}: {sounds:?}"
            );
            assert_eq!(row(&harness, 1)?.selected_sound().key.number(), 53);
            if target == 0 {
                click(&mut harness, &button);
                assert_eq!(sound_names(&harness, 0)?.len(), count);
            }
        }
    }
    Ok(())
}

#[test]
fn replacing_a_saved_instrument_cannot_take_a_preset_chosen_at_the_same_time() -> TestResult {
    for number in [1, 2] {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut harness = shown(app_in(folder.path(), shared_ride(1)?));
        click(&mut harness, "Track 1 edit the instrument");
        click(&mut harness, "Track 1 save to my instruments");
        let saved = std::fs::read(&file)?;
        if number == 2 {
            click(&mut harness, "Track 2 edit the instrument");
        }
        click(&mut harness, "Track 1 colour forest");
        let replace = "Track 1 replace my ride in my instruments";
        click(&mut harness, &format!("Track {number} load preset"));
        together(&mut harness, ["Ride · Bell · Ping", replace]);
        assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
        assert!(
            std::fs::read(&file)? == saved,
            "new preset reached Replace from track {number}"
        );
        harness.get_by_label(replace).click_accesskit();
        harness.run();
        let shelf = Shelf::open(Some(file)).0;
        assert_eq!(
            shelf
                .own()
                .first()
                .ok_or("lost Ride")?
                .sounds
                .get(0)
                .key
                .number(),
            53
        );
    }
    Ok(())
}

#[test]
fn tab_immediately_after_undo_at_the_sound_limit_reaches_the_name() -> TestResult {
    let mut model = four_tracks();
    model.rows.truncate(1);
    let mut made = shaker()?;
    while made.sounds.add_like(0).is_some() {}
    row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
    let mut harness = shown(quiet_for(model));
    click(&mut harness, "Track 1 edit the instrument");
    let duplicate = "Track 1 duplicate sound";
    let button = harness.get_by_label(duplicate);
    assert!(button.accesskit_node().is_disabled());

    click(&mut harness, "Track 1 remove the sound");
    harness.get_by_label(duplicate).focus();
    harness.run();
    let button = harness.get_by_label(duplicate);
    assert!(button.accesskit_node().is_focused());
    harness
        .input_mut()
        .events
        .extend(super::test_support::history_keys(egui::Modifiers::COMMAND));
    harness.step();
    harness.key_press(egui::Key::Tab);
    harness.run();
    let button = harness.get_by_label(duplicate);
    assert!(button.accesskit_node().is_disabled());
    let name = harness.get_by_label("Track 1 sound name");
    assert!(name.accesskit_node().is_focused());
    Ok(())
}

/// Discover actions in reading order between the panel's name field and Done.
/// Text and number fields have their own editing and Undo behaviour.
fn instrument_actions(
    harness: &Harness<'static, DrumApp>,
    track: usize,
) -> Result<BTreeSet<String>, &'static str> {
    let name = format!("Track {track} instrument name");
    let done = format!("Track {track} done with the instrument");
    let mut actions = BTreeSet::new();
    let panel = harness
        .root()
        .children_recursive()
        .skip_while(|node| node.accesskit_node().label().as_ref() != Some(&name));
    for element in panel {
        let node = element.accesskit_node();
        if !node.is_disabled()
            && !node.is_text_input()
            && node.numeric_value().is_none()
            && node.data().supports_action(egui::accesskit::Action::Focus)
        {
            let label = node.label().ok_or("unlabelled instrument action")?;
            let last = label == done;
            actions.insert(label);
            if last {
                break;
            }
        }
    }
    assert!(actions.contains(&done));
    assert!(actions.contains(&format!("Track {track} listen")));
    Ok(actions)
}

fn check_history_focus(
    harness: &mut Harness<'static, DrumApp>,
    before: &Model,
    restored: &str,
    edited: &str,
) {
    let after = harness.state().model.clone();
    harness.get_by_label(edited).focus();
    harness.run();
    assert!(
        harness.get_by_label(edited).accesskit_node().is_focused(),
        "{edited}"
    );
    let undo = egui::Modifiers::COMMAND;
    let redo = undo | egui::Modifiers::SHIFT;
    for (keys, label, model) in [(undo, restored, before), (redo, edited, &after)] {
        harness.key_press_modifiers(keys, egui::Key::Z);
        harness.run();
        assert_eq!(&harness.state().model, model);
        assert!(
            harness.get_by_label(label).accesskit_node().is_focused(),
            "{label} shift={}",
            keys.shift
        );
    }
}

fn check_surviving_actions(harness: &mut Harness<'static, DrumApp>, clicks: &[&str]) -> TestResult {
    let before = harness.state().model.clone();
    let original = instrument_actions(harness, 1)?;
    for label in clicks {
        click(harness, label);
    }
    assert_ne!(before, harness.state().model, "{clicks:?}");
    let changed = instrument_actions(harness, 1)?;
    for label in original.intersection(&changed) {
        check_history_focus(harness, &before, label, label);
    }
    Ok(())
}

#[test]
fn actions_survive_undo_and_redo_when_the_saved_buttons_change() -> TestResult {
    for clicks in [
        &["Track 1 colour forest"][..],
        &["Track 1 load preset", "Ride · Bell · Ping"],
        &["Track 1 add from kit", "Ride · Bell · Ping"],
        &["Track 1 duplicate sound"],
        &["Track 1 remove the sound"],
    ] {
        let folder = tempfile::tempdir()?;
        let mut model = shared_ride(1)?;
        model.add_sound(0);
        model.set_sound(0, SoundChoice::builtin(0));
        let mut harness = shown(app_in(folder.path(), model));
        click(&mut harness, "Track 1 edit the instrument");
        click(&mut harness, "Track 1 save to my instruments");
        check_surviving_actions(&mut harness, clicks)?;
    }
    Ok(())
}

#[test]
fn undoing_a_wav_duplicate_keeps_focus_but_rejects_a_late_click_on_the_copy() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut model = shared_ride(1)?;
    assert!(model.add_sound_file(0, &write_wav(folder.path(), "clap.wav")?));
    let mut harness = shown(app_in(folder.path(), model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    let knobs = "Track 1 use the knobs instead";
    assert!(instrument_actions(&harness, 1)?.contains(knobs));
    check_surviving_actions(&mut harness, &["Track 1 duplicate sound"])?;
    assert!(instrument_actions(&harness, 1)?.contains(knobs));

    let late = delayed_click(harness.get_by_label(knobs));
    undo(&mut harness);
    harness.event(late);
    harness.run();
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn the_keyboard_follows_a_sound_through_a_preset_rename() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = shown(app_in(folder.path(), shared_ride(1)?));
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 1 save to my instruments");
    let before = harness.state().model.clone();
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 51);
    click(&mut harness, "Track 1 load preset");
    click(&mut harness, "Ride · Bell · Ping");
    assert_eq!(row(&harness, 0)?.selected_sound().key.number(), 53);
    check_history_focus(
        &mut harness,
        &before,
        "Track 1 sound Bright",
        "Track 1 sound Ping",
    );
    Ok(())
}

#[test]
fn the_keyboard_follows_a_sound_that_moves_when_its_neighbour_is_removed() -> TestResult {
    let mut model = shared_ride(1)?;
    model.add_sound(0);
    model.set_sound(0, SoundChoice::builtin(0));
    let mut harness = shown(quiet_for(model.clone()));
    click(&mut harness, "Track 1 edit the instrument");
    assert_eq!(sound_names(&harness, 0)?, ["Bright", "Bright 2"]);
    click(&mut harness, "Track 1 remove the sound");
    assert_eq!(sound_names(&harness, 0)?, ["Bright 2"]);
    let moved = "Track 1 sound Bright 2";
    check_history_focus(&mut harness, &model, moved, moved);
    Ok(())
}

#[test]
fn undo_and_redo_keep_the_keyboard_on_the_instrument_action() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut model = four_tracks();
    model.rows.truncate(2);
    let mut made = shaker()?;
    made.sounds.add_like(0);
    let shared = Arc::new(made);
    for track in &mut model.rows {
        track.set_instrument(Arc::clone(&shared));
    }
    let output = fake::output();
    let host = fake::host([Ok(std::rc::Rc::clone(&output))]);
    host.borrow_mut().data_folder = Some(folder.path().to_owned());
    let (menu, events) = std::sync::mpsc::channel();
    let mut harness = shown(with_model(host, model.clone()).with_menu_events(events));
    harness.set_size(egui::vec2(1100.0, 1700.0));
    harness.run();
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 2 edit the instrument");
    click(&mut harness, "Track 1 colour forest");
    let coloured = harness.state().model.clone();
    harness
        .get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some("Track 1 stick")
        })
        .set_value_accesskit(0.51);
    harness.run();
    let edited = harness.state().model.clone();
    assert_ne!(coloured, model);
    assert_ne!(edited, coloured);

    let listen = "Track 2 listen";
    for action in instrument_actions(&harness, 2)? {
        let label = action.as_str();
        harness.get_by_label(label).focus();
        harness.run();
        assert!(
            harness.get_by_label(label).accesskit_node().is_focused(),
            "{label}"
        );
        let mut check = |action, by_key: bool, frames: &[usize], expected: &Model| -> TestResult {
            let mut keys = egui::Modifiers::COMMAND;
            keys.shift = action == MenuAction::Redo;
            for &presses in frames {
                for _ in 0..presses {
                    if by_key {
                        harness
                            .input_mut()
                            .events
                            .extend(super::test_support::history_keys(keys));
                    } else {
                        menu.send(action)?;
                    }
                }
                harness.step();
            }
            let case = format!("{label} {action:?} by_key={by_key} frames={frames:?}");
            if label == listen {
                // Compare on the first frame after Undo, before the window settles.
                output.borrow_mut().calls.clear();
                harness.key_press(egui::Key::Space);
            }
            harness.run();
            assert_eq!(&harness.state().model, expected, "{case}");
            assert!(
                harness.get_by_label(label).accesskit_node().is_focused(),
                "{case}"
            );
            if label == listen {
                let calls = &output.borrow().calls;
                assert!(
                    matches!(calls.as_slice(), [fake::Call::Strike(1, _)]),
                    "{case} {calls:?}"
                );
            }
            Ok(())
        };

        for by_key in [false, true] {
            for (frames, undone) in [(&[1][..], &coloured), (&[2], &model), (&[1, 1], &model)] {
                check(MenuAction::Undo, by_key, frames, undone)?;
                check(MenuAction::Redo, by_key, frames, &edited)?;
            }
        }
    }
    Ok(())
}

#[test]
fn replacing_a_namesake_on_another_track_expires_a_waiting_replace() -> TestResult {
    let folder = tempfile::tempdir()?;
    let file = folder.path().join("instruments.json");
    let mut model = four_tracks();
    model.rows.truncate(2);
    for (index, tint) in [Tint::Sand, Tint::Brown].into_iter().enumerate() {
        row_mut(&mut model, index)?.set_instrument(Arc::new(MadeInstrument { tint, ..shaker()? }));
    }
    let mut harness = shown(app_in(folder.path(), model));
    harness.set_size(egui::vec2(1100.0, 1700.0));
    harness.run();
    click(&mut harness, "Track 1 edit the instrument");
    click(&mut harness, "Track 2 edit the instrument");
    click(&mut harness, "Track 1 save to my instruments");
    click(&mut harness, "Track 1 colour forest");
    let replace = "Track 2 replace shaker in my instruments";
    let stale = delayed_click(harness.get_by_label(replace));
    click(&mut harness, "Track 1 replace shaker in my instruments");
    let saved = || -> Result<Tint, Box<dyn Error>> {
        Ok(Shelf::open(Some(file.clone()))
            .0
            .own()
            .first()
            .ok_or("lost Shaker")?
            .tint)
    };
    assert_eq!(saved()?, Tint::Forest);
    harness.event(stale);
    harness.run();
    assert_eq!(saved()?, Tint::Forest);
    click(&mut harness, replace);
    assert_eq!(saved()?, Tint::Brown);
    Ok(())
}

#[test]
fn save_keeps_another_windows_change_to_who_shares_an_instrument() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("groove.json");
    let made = Arc::new(shaker()?);
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::clone(&made));
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    row_mut(&mut model, 2)?.set_instrument(Arc::clone(&made));
    let mut app = quiet_for(model.clone());
    assert!(app.save_to(&path));

    // The other window moves the third track to the second one's copy.
    let other = model.made_of(1).ok_or("no second instrument")?;
    row_mut(&mut model, 2)?.set_instrument(other);
    syzygy_document::storage::save(&path, &model)?;
    let theirs = std::fs::read(&path)?;

    app.model.bpm = Tempo::clamped(66);
    assert!(!app.save(&egui::Context::default()));
    assert!(status_text(&app)?.contains("it was changed outside this window"));
    assert_eq!(std::fs::read(&path)?, theirs);
    Ok(())
}
