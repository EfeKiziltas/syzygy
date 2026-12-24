//! Making instruments in the window, operated like a user would.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy::instrument::Tint;
use syzygy::instrument::shelf::Shelf;
use syzygy::model::{Model, SoundChoice};
use syzygy_audio::MAX_TRACKS;
use syzygy_engine::Instrument;

use super::DrumApp;
use super::test_support::{quiet_for, with_model, with_sound_for};
use super::ui_tests::{row, window};
use crate::fake;
use crate::fixtures::{four_tracks, row_mut, shaker};
use crate::menu::MenuAction;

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
    host.borrow_mut().recovery = Some(folder.join("recovery.json"));
    with_model(host, model)
}

/// Clicks what is called `label`.
fn click(harness: &mut Harness<'static, DrumApp>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

/// Opens the instrument list of the track with this number and clicks on an entry.
fn choose(harness: &mut Harness<'static, DrumApp>, track: usize, entry: &str) {
    click(harness, &format!("Track {track} instrument"));
    click(harness, entry);
}

fn status<'a>(harness: &'a Harness<'static, DrumApp>) -> Option<(&'a str, bool)> {
    let status = harness.state().shown()?;
    Some((status.text.as_str(), status.is_error))
}

#[test]
fn a_track_gets_an_instrument_of_its_own_and_undo_takes_it_back() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    choose(&mut harness, 1, "Make an instrument…");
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
    choose(&mut harness, 2, "Change Shaker…");
    assert!(harness.query_by_label("Track 2 instrument name").is_some());
    click(&mut harness, "Track 2 done with the instrument");
    assert!(harness.query_by_label("Track 2 instrument name").is_none());
    assert_eq!(harness.state().model, model);
    Ok(())
}

#[test]
fn a_changed_instrument_is_heard() -> TestResult {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.set_instrument(Arc::new(shaker()?));
    let (app, output, _) = with_sound_for(model);
    let mut harness = shown(app);
    output.borrow_mut().calls.clear();
    choose(&mut harness, 1, "Change Shaker…");
    // Its colour is not heard, but where a knob stands is.
    click(&mut harness, "Track 1 start from");
    click(&mut harness, "Tom");
    let calls = output.borrow().calls.clone();
    let last = calls.iter().rev().find_map(fake::Call::arrangement);
    let sounds = last.ok_or("no arrangement was sent")?.sounds();
    let expected = row(&harness, 0)?.instrument.own_sound(0).sounds(44_100);
    assert_eq!(sounds.first(), Some(&expected));
    Ok(())
}

#[test]
fn an_instrument_is_kept_for_other_patterns_until_it_is_removed() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 4, "Make an instrument…");
    click(&mut harness, "Track 4 add to my instruments");
    assert_eq!(
        status(&harness),
        Some(("My Kick is in my instruments", false))
    );
    // There is nothing to update until it changes.
    click(&mut harness, "Track 4 colour forest");
    click(&mut harness, "Track 4 update my instruments");

    // Another start of the app, with another pattern.
    let mut next = shown(app_in(folder.path(), four_tracks()));
    choose(&mut next, 2, "My Kick");
    let chosen = row(&next, 1)?.instrument.made().ok_or("not chosen")?;
    assert_eq!(Some(chosen), row(&harness, 3)?.instrument.made());
    assert_eq!(chosen.tint, Tint::Forest);

    choose(&mut next, 2, "Change My Kick…");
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
        is_error && text.contains("Move instruments.json aside"),
        "{text}"
    );
    choose(&mut harness, 1, "Make an instrument…");
    let button = harness.get_by_label("Track 1 add to my instruments");
    assert!(button.accesskit_node().is_disabled());
    assert_eq!(std::fs::read_to_string(&file)?, "precious");
    Ok(())
}

#[test]
fn a_failure_to_keep_an_instrument_is_told() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = shown(app_in(folder.path(), four_tracks()));
    choose(&mut harness, 1, "Make an instrument…");
    // Broken since the app started.
    std::fs::write(folder.path().join("instruments.json"), "broken")?;
    click(&mut harness, "Track 1 add to my instruments");
    let (text, is_error) = status(&harness).ok_or("no status")?;
    assert!(
        is_error && text.contains("not a list of instruments"),
        "{text}"
    );
    Ok(())
}

#[test]
fn a_wav_file_is_said_to_hide_the_instrument() -> TestResult {
    let mut model = four_tracks();
    let first = row_mut(&mut model, 0)?;
    first.set_instrument(Arc::new(shaker()?));
    first.sound = SoundChoice::Custom("/kick.wav".into());
    let mut harness = shown(quiet_for(model));
    let hides = "This track plays a WAV file. Choose “As made” as its sound to hear these.";
    choose(&mut harness, 1, "Change Shaker…");
    assert!(harness.query_by_label(hides).is_some());
    click(&mut harness, "Track 1 sound");
    click(&mut harness, "As made");
    assert!(harness.query_by_label(hides).is_none());
    Ok(())
}

#[test]
fn the_menu_adds_a_track_with_a_new_instrument_while_there_is_room() -> TestResult {
    let mut harness = shown(quiet_for(four_tracks()));
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    app.perform(MenuAction::NewInstrument, &ctx, Instant::now());
    harness.run();
    assert!(row(&harness, 4)?.instrument.made().is_some());
    assert!(harness.query_by_label("Track 5 instrument name").is_some());

    let app = harness.state_mut();
    for _ in 0..=MAX_TRACKS {
        app.perform(MenuAction::NewInstrument, &ctx, Instant::now());
    }
    assert_eq!(app.model.rows.len(), MAX_TRACKS);
    let (text, is_error) = status(&harness).ok_or("no status")?;
    assert!(is_error && text.contains("no room"), "{text}");
    Ok(())
}

#[test]
fn an_instrument_is_listed_once_where_it_is_found_first() -> TestResult {
    let folder = tempfile::tempdir()?;
    let made = Arc::new(shaker()?);
    let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
    shelf.keep(Arc::clone(&made))?;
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
