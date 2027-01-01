//! Tests of opening and saving patterns, and of the window title.

use std::error::Error;
use std::rc::Rc;
use std::time::Instant;

use eframe::egui;
use egui_kittest::kittest::Queryable as _;
use syzygy_audio::Transport;

use super::DrumApp;
use super::closing::{Offer, Then};
use super::test_support::{
    age, answer, calls, delayed_click, fresh_sound, harness, harness_for, quiet, quiet_with_host,
    replace_wav, silent, status_text, tempo, window_commands, with_menu, with_sound, write_wav,
};
use crate::fake::{self, Call, Queue};
use crate::host::FileRequest;
use crate::menu::{Export, MenuAction};
use syzygy::notice::Level;
use syzygy_document::arrangement::Snapshot;
use syzygy_document::exports::EXPORT_SAMPLE_RATE;
use syzygy_document::fixtures::row;
use syzygy_document::model::SoundChoice;
use syzygy_document::storage;
use syzygy_engine::Step;

#[test]
fn the_file_buttons_exist() {
    let harness = harness();
    harness.get_by_label("Open…");
    harness.get_by_label("Save as…");
    harness.get_by_label("Export MIDI…");
    harness.get_by_label("Export WAV…");
}

#[test]
fn save_then_open_restores_the_model() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("pattern.json");
    let mut saver = quiet();
    saver.model.cycle_step(0, 1);
    saver.model.set_own_bpm(1, Some(tempo(133)));
    saver.model.bpm = tempo(87);
    saver.save_to(&path);
    assert_eq!(status_text(&saver)?, "Saved pattern.json");

    let (mut opener, output, _host) = with_sound();
    opener.send_changes();
    output.borrow_mut().calls.clear();
    opener.open_from(&path);
    assert_eq!(opener.model, saver.model);
    opener.send_changes();
    // Everything is sent again, the master too, although it did not change.
    assert!(matches!(
        calls(&output).as_slice(),
        [Call::Arrangement(_), Call::Tempo(87), Call::Master(_)]
    ));
    // So is a pattern that equals the one already playing.
    output.borrow_mut().calls.clear();
    opener.open_from(&path);
    opener.send_changes();
    assert_eq!(calls(&output).len(), 3);
    assert_eq!(status_text(&opener)?, "Opened pattern.json");
    assert_eq!(opener.shown().map(|s| s.level), Some(Level::Info));
    Ok(())
}

#[test]
fn opening_a_missing_file_keeps_the_model() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, output, _host) = with_sound();
    app.send_changes();
    output.borrow_mut().calls.clear();
    let before = app.model.clone();
    app.open_from(&directory.path().join("missing.json"));
    assert_eq!(app.model, before);
    app.send_changes();
    assert_eq!(calls(&output), Vec::new());
    assert!(status_text(&app)?.starts_with("Could not open missing.json"));
    assert_eq!(app.shown().map(|s| s.level), Some(Level::Error));
    Ok(())
}

#[test]
fn opening_a_pattern_reads_a_replaced_sound_file_again() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let replaced = write_wav(directory.path(), "hit.wav")?;
    let kept = write_wav(directory.path(), "kept.wav")?;
    age(&kept)?;
    let pattern = directory.path().join("pattern.json");
    let mut app = quiet();
    app.set_custom_sound(0, replaced.clone());
    app.set_custom_sound(1, kept);
    assert!(app.save_to(&pattern));
    let (old, _) = app.resolve_arrangement(&Snapshot::of(&app.model), 44_100);
    let _ = app.resolve_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);

    replace_wav(&replaced)?;
    app.open_from(&pattern);
    for rate in [44_100, EXPORT_SAMPLE_RATE] {
        let (new, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), rate);
        assert_eq!(problems, Vec::new());
        assert_eq!(new.sound(0), Some(&fresh_sound(&replaced, rate)?));
    }
    // The file that did not change was not read again.
    let (new, _) = app.resolve_arrangement(&Snapshot::of(&app.model), 44_100);
    let (before, after) = (old.sound(1), new.sound(1));
    assert!(before.zip(after).is_some_and(|(a, b)| a.is_same(b)));
    Ok(())
}

#[test]
fn cancelling_a_waiting_play_precedes_a_file_dialog() -> Result<(), Box<dyn Error>> {
    for refused in [false, true] {
        let (mut harness, menu, output, host) = with_menu();
        host.borrow_mut().watched = Some(Rc::clone(&output));
        if refused {
            output.borrow_mut().queue = Queue::Full(1);
        }
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        output.borrow_mut().calls.clear();
        menu.send(MenuAction::TogglePlay)?;
        menu.send(MenuAction::SaveAs)?;
        harness.step();
        assert_eq!(host.borrow().heard_when_asked, [vec![Call::Stop]]);
        harness.step();
        assert_eq!(calls(&output), [Call::Stop]);
    }
    Ok(())
}

#[test]
fn a_stop_asked_for_before_a_file_dialog_is_sent_before_it_opens() -> Result<(), Box<dyn Error>> {
    for transport in [Transport::CountingIn, Transport::Playing] {
        let (mut harness, menu, output, host) = with_menu();
        host.borrow_mut().watched = Some(Rc::clone(&output));
        output.borrow_mut().transport = transport;
        harness.step();
        output.borrow_mut().calls.clear();

        // Both in one frame, Stop first.
        menu.send(MenuAction::TogglePlay)?;
        menu.send(MenuAction::SaveAs)?;
        harness.step();
        assert_eq!(host.borrow().asked.len(), 1);
        assert_eq!(host.borrow().heard_when_asked, vec![vec![Call::Stop]]);
    }
    Ok(())
}

#[test]
fn a_stop_that_is_tried_again_does_not_wait_for_a_file_dialog() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "hit.wav")?;
    let exported = directory.path().join("loop.wav");
    let (mut harness, menu, output, host) = with_menu();
    harness.state_mut().set_custom_sound(0, sound.clone());
    harness.step();

    // Stop is asked for while playing, and the audio thread does not take it.
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().queue = Queue::Full(1);
    menu.send(MenuAction::TogglePlay)?;
    harness.step();
    assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
    output.borrow_mut().calls.clear();

    // The next frame opens a file dialog, and what follows from it is
    // sent to the audio thread: Stop went before.
    replace_wav(&sound)?;
    host.borrow_mut().answers.push_back(exported);
    menu.send(MenuAction::Export(Export::Wav))?;
    harness.step();
    let sent = calls(&output);
    assert_eq!(sent.first(), Some(&Call::Stop), "{sent:?}");
    assert!(sent.iter().any(|call| call.arrangement().is_some()));
    Ok(())
}

#[test]
fn a_menu_choice_saves_to_the_chosen_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut harness, menu, _output, host) = with_menu();
    let path = directory.path().join("from-menu.json");
    answer(&host, path.clone());
    menu.send(MenuAction::SaveAs)?;
    harness.step();
    assert!(path.exists());
    Ok(())
}

#[test]
fn a_save_with_invalid_notation_says_what_it_left_out_and_the_pattern_stays_edited()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("p.json");
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    answer(&host, path.clone());
    assert!(app.save_as(&ctx));
    let status = |app: &DrumApp| app.shown().map(|s| (s.text.clone(), s.level));
    assert_eq!(status(&app), Some(("Saved p.json".to_owned(), Level::Info)));
    assert!(!app.is_edited());

    // Typing something that is not notation into track 2.
    app.model.set_notation(1, "X..q");
    assert!(app.is_edited());
    assert!(app.save(&ctx));
    assert_eq!(
        status(&app),
        Some((
            "Saved p.json, without the invalid text in track 2".to_owned(),
            Level::Warning
        ))
    );
    // The save kept the last valid cell, so the text in the field is still unsaved.
    assert!(app.is_edited());
    assert_eq!(app.window_title(), "p.json (edited) — Syzygy");
    // Asking to open another pattern or to quit asks about it first.
    app.ask_first(Then::Open, &ctx);
    assert_eq!(app.pending_action(), Some(Then::Open));
    app.answer(super::closing::Answer::Cancel, &ctx);
    app.ask_first(Then::Quit, &ctx);
    assert_eq!(app.pending_action(), Some(Then::Quit));
    app.answer(super::closing::Answer::Cancel, &ctx);

    // Two and three tracks are named in words.
    app.model.set_notation(0, "?");
    assert!(app.save(&ctx));
    assert_eq!(
        status(&app).map(|s| s.0),
        Some("Saved p.json, without the invalid text in tracks 1 and 2".to_owned())
    );
    app.model.set_notation(3, "!");
    assert!(app.save(&ctx));
    assert_eq!(
        status(&app).map(|s| s.0),
        Some("Saved p.json, without the invalid text in tracks 1, 2 and 4".to_owned())
    );

    // Writing valid notation again ends it: the next save is plain, and the pattern is clean.
    for track in [0, 1, 3] {
        app.model.set_notation(track, "X...");
    }
    assert!(app.is_edited());
    assert!(app.save(&ctx));
    assert_eq!(status(&app), Some(("Saved p.json".to_owned(), Level::Info)));
    assert!(!app.is_edited());
    assert_eq!(app.window_title(), "p.json — Syzygy");
    Ok(())
}

#[test]
fn the_file_buttons_ask_for_the_right_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (app, _output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();

    let saved = harness.state().model.clone();
    let save = directory.path().join("kept.json");
    answer(&host, save.clone());
    harness.get_by_label("Save as…").click();
    harness.run();
    assert!(save.exists());
    harness.get_by_label("Saved kept.json");

    // Changing the model and opening the saved file brings the old one
    // back, once the unsaved change has been given up.
    harness.state_mut().model.cycle_step(0, 1);
    answer(&host, save);
    harness.get_by_label("Open…").click();
    harness.run();
    harness.get_by_label("Discard changes").click();
    harness.run();
    assert_eq!(harness.state().model, saved);
    harness.get_by_label("Opened kept.json");

    let midi = directory.path().join("beat.mid");
    answer(&host, midi.clone());
    harness.get_by_label("Export MIDI…").click();
    harness.run();
    fake::run_jobs(&host);
    harness.run();
    assert!(std::fs::read(&midi)?.starts_with(b"MThd"));

    let wav = directory.path().join("beat.wav");
    answer(&host, wav.clone());
    harness.get_by_label("Export WAV…").click();
    harness.run();
    fake::run_jobs(&host);
    harness.run();
    assert!(std::fs::read(&wav)?.starts_with(b"RIFF"));

    let svg = directory.path().join("beat.svg");
    answer(&host, svg.clone());
    harness.get_by_label("Export overview…").click();
    harness.run();
    fake::run_jobs(&host);
    harness.run();
    assert!(std::fs::read_to_string(&svg)?.starts_with("<?xml"));
    harness.get_by_label("Exported beat.svg");

    assert_eq!(
        host.borrow().asked,
        vec![
            FileRequest::SavePattern,
            FileRequest::OpenPattern,
            FileRequest::Export(Export::Midi),
            FileRequest::Export(Export::Wav),
            FileRequest::Export(Export::Overview)
        ]
    );
    Ok(())
}

#[test]
fn cancelling_a_dialog_changes_nothing() {
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    for button in ["Open…", "Save as…", "Export MIDI…", "Export WAV…"] {
        harness.get_by_label(button).click();
        harness.run();
    }
    assert_eq!(host.borrow().asked.len(), 4);
    assert!(harness.state().shown().is_none());
    assert_eq!(calls(&output).len(), 0);
}

#[test]
fn choosing_load_wav_asks_for_a_file_and_uses_it() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "mine.wav")?;
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();

    // Cancelled first: nothing changes.
    let original = row(&harness.state().model, 1)?.sound.clone();
    harness.get_by_label("Track 2 sound").click();
    harness.run();
    harness.get_by_label("Load WAV…").click();
    harness.run();
    assert_eq!(calls(&output).len(), 0);
    assert_eq!(row(&harness.state().model, 1)?.sound, original);

    // Then a file: the track plays it, and the new sounds are sent.
    answer(&host, sound.clone());
    harness.get_by_label("Track 2 sound").click();
    harness.run();
    harness.get_by_label("Load WAV…").click();
    harness.run();
    harness.run();
    assert_eq!(
        row(&harness.state().model, 1)?.sound,
        SoundChoice::file(sound)
    );
    // The new sounds are sent, and the track is heard once.
    let sent = calls(&output);
    assert!(
        matches!(
            sent.as_slice(),
            [Call::Arrangement(_), Call::Strike(1, Step::Accent)]
        ),
        "{sent:?}"
    );
    harness.get_by_label("Track 2 sound");
    assert_eq!(host.borrow().asked, vec![FileRequest::LoadSound; 2]);
    Ok(())
}

#[test]
fn a_wav_for_a_removed_last_track_has_no_effect() {
    let (mut app, output, _) = with_sound();
    app.model.remove_row(3);
    let before = app.model.clone();
    app.set_custom_sound(3, "unused.wav".into());
    assert_eq!(app.model, before);
    assert_eq!(calls(&output).len(), 0);
}

#[test]
fn dialogs_propose_the_name_and_folder_of_the_open_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("seven.json");
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    app.perform(MenuAction::SaveAs, &ctx, Instant::now());
    assert!(app.save_to(&path));
    app.perform(MenuAction::Export(Export::Midi), &ctx, Instant::now());
    app.run_sound_dialog(0);
    let proposed: Vec<_> = host
        .borrow()
        .suggested
        .iter()
        .map(|proposed| (proposed.name.clone(), proposed.folder.clone()))
        .collect();
    let folder = Some(directory.path().to_owned());
    assert_eq!(
        proposed,
        [
            (Some("pattern.json".to_owned()), None),
            (Some("seven.mid".to_owned()), folder.clone()),
            (None, folder),
        ]
    );
    Ok(())
}

#[test]
fn saving_to_an_unwritable_place_is_an_error() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let mut app = silent();
    // A directory cannot be written as a file.
    let folder = tempfile::tempdir_in(directory.path())?;
    assert!(!app.save_to(folder.path()));
    assert!(status_text(&app)?.starts_with("Could not save"));
    assert_eq!(app.shown().map(|s| s.level), Some(Level::Error));
    assert!(app.save_point.path().is_none());
    Ok(())
}

// ---- unsaved changes -----------------------------------------------------

/// The file holds the last valid cell, so typing exactly that again leaves
/// nothing to save.
#[test]
fn correcting_invalid_text_to_what_was_saved_leaves_nothing_to_save() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let mut app = quiet();
    let cell = app.model.rows.first().ok_or("no row")?.cell.to_string();
    app.model.set_notation(0, "Xq");
    assert!(app.save_to(&directory.path().join("p.json")));
    assert!(app.is_edited());
    app.model.set_notation(0, &cell);
    assert!(!app.is_edited());
    Ok(())
}

/// The recovered pattern is in no file, even when it says the same as the
/// pattern a new window starts with.
#[test]
fn a_restored_pattern_like_the_starting_one_is_still_edited() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let mut app = quiet();
    app.recovered = Some(app.model.clone());
    app.settle_offer(Offer::Restore);
    assert!(app.is_edited());
    assert_eq!(app.window_title(), "Untitled (edited) — Syzygy");
    assert!(app.save_to(&directory.path().join("p.json")));
    assert!(!app.is_edited());
    Ok(())
}

#[test]
fn a_pattern_is_edited_once_it_differs_from_the_saved_one() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("kept.json");
    let (mut app, host) = quiet_with_host();
    assert!(!app.is_edited());
    assert_eq!(app.window_title(), "Untitled — Syzygy");

    app.model.cycle_step(0, 1);
    assert!(app.is_edited());
    assert_eq!(app.window_title(), "Untitled (edited) — Syzygy");

    // Changing it back is not an edit any more.
    app.model.cycle_step(0, 1);
    app.model.cycle_step(0, 1);
    app.model.cycle_step(0, 1);
    assert!(!app.is_edited());

    app.model.cycle_step(0, 1);
    answer(&host, path.clone());
    assert!(app.save_as(&egui::Context::default()));
    assert!(!app.is_edited());
    assert_eq!(app.window_title(), "kept.json — Syzygy");
    Ok(())
}

#[test]
fn the_title_is_sent_when_it_changes_and_only_then() {
    // The first frame sends it; an unchanged title is not sent again.
    let mut harness = harness();
    harness.step();
    assert_eq!(harness.state().title, "Untitled — Syzygy");
    assert_eq!(window_commands(&harness), []);
    harness.state_mut().model.cycle_step(0, 1);
    harness.step();
    assert!(
        window_commands(&harness).contains(&egui::ViewportCommand::Title(
            "Untitled (edited) — Syzygy".to_owned()
        ))
    );
}

#[test]
fn save_writes_to_the_current_file_and_asks_only_when_there_is_none() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("kept.json");
    let (app, _output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();

    // No file yet: Save asks where, like Save as.
    answer(&host, path.clone());
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(host.borrow().asked, vec![FileRequest::SavePattern]);
    harness.get_by_label("Saved kept.json");

    // Now it knows: no question, and the new text is in the file.
    harness.state_mut().model.cycle_step(0, 1);
    assert!(harness.state().is_edited());
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(host.borrow().asked, vec![FileRequest::SavePattern]);
    assert_eq!(storage::load(&path)?, harness.state().model);
    assert!(!harness.state().is_edited());

    // Save as asks again, and moves the current file.
    let other = directory.path().join("other.json");
    answer(&host, other.clone());
    harness.get_by_label("Save as…").click();
    harness.run();
    assert_eq!(harness.state().save_point.path(), Some(other.as_path()));
    let mut files = std::fs::read_dir(directory.path())?
        .map(|entry| entry.map(|file| file.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    files.sort_unstable();
    assert_eq!(
        files,
        [
            ".kept.json.lock",
            ".other.json.lock",
            "kept.json",
            "other.json"
        ]
    );
    Ok(())
}

#[test]
fn cancelling_save_as_or_failing_to_save_keeps_the_edit() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    let ctx = egui::Context::default();
    app.model.cycle_step(0, 1);
    assert!(!app.save(&ctx));
    assert!(app.is_edited());
    // A folder cannot be written as a file.
    let folder = tempfile::tempdir_in(directory.path())?;
    answer(&host, folder.path().to_owned());
    assert!(!app.save(&ctx));
    assert!(app.is_edited());
    assert!(app.save_point.path().is_none());
    Ok(())
}

#[test]
fn a_file_that_something_else_changed_is_not_overwritten_by_save() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("groove.json");
    let ctx = egui::Context::default();
    let mut app = quiet();
    assert!(app.save_to(&path));
    app.model.cycle_step(0, 0);
    assert!(app.save(&ctx));

    let other = std::fs::read_to_string(&path)?.replace("\"bpm\": ", "\"bpm\": 1");
    std::fs::write(&path, &other)?;
    app.model.cycle_step(0, 1);
    assert!(!app.save(&ctx));
    assert!(status_text(&app)?.starts_with("Did not save groove.json: it was changed outside"));
    assert_eq!(std::fs::read_to_string(&path)?, other);
    // Nor is one that cannot be read any more.
    std::fs::write(&path, "nothing")?;
    assert!(!app.save(&ctx));
    // One that is gone has nothing to lose, and Save as is a choice.
    std::fs::remove_file(&path)?;
    assert!(app.save(&ctx));
    std::fs::write(&path, &other)?;
    assert!(app.save_to(&path));
    assert_ne!(std::fs::read_to_string(&path)?, other);
    Ok(())
}

#[test]
fn save_respects_the_other_writers_lock_and_keeps_the_edit() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("song.json");
    let old_name = dir.path().join("song.json.lock");
    std::fs::write(&old_name, b"keep")?;
    let mut app = quiet();
    assert!(app.save_to(&path));
    let before = std::fs::read(&path)?;
    let writer = std::fs::File::options()
        .write(true)
        .open(dir.path().join(".song.json.lock"))?;
    assert_eq!(writer.metadata()?.len(), 0);
    writer.try_lock()?;
    let ctx = egui::Context::default();
    app.model.bpm = tempo(73);
    assert!(!app.save(&ctx));
    assert!(app.is_edited());
    assert!(status_text(&app)?.contains("another window"));
    assert_eq!(std::fs::read(&path)?, before);
    assert!(!app.save_to(&path));
    assert!(app.is_edited());
    assert_eq!(std::fs::read(&path)?, before);
    let mut other = app.model.clone();
    other.bpm = tempo(136);
    storage::save(&path, &other)?;
    assert!(!app.save(&ctx));
    assert!(status_text(&app)?.contains("another window"));
    writer.unlock()?;
    assert!(!app.save(&ctx));
    assert!(status_text(&app)?.contains("changed outside"));
    assert_eq!(storage::load(&path)?.bpm, tempo(136));
    assert!(app.is_edited());
    assert!(app.save_to(&path));
    assert_eq!(storage::load(&path)?.bpm, tempo(73));
    assert_eq!(std::fs::read(old_name)?, b"keep");
    Ok(())
}

#[test]
fn saving_again_works_even_for_a_maximum_length_name() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join(format!("{}.json", "a".repeat(250)));
    let mut app = quiet();
    assert!(app.save_to(&path));
    app.model.bpm = tempo(73);
    assert!(app.save(&egui::Context::default()));
    assert_eq!(storage::load(&path)?.bpm, tempo(73));
    Ok(())
}

#[test]
fn patterns_and_exports_cannot_replace_the_apps_files() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let data = dir.path().join("Syzygy");
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.clone());
    let mut app = DrumApp::new(Box::new(fake::FakeHost(Rc::clone(&host))));
    let ctx = egui::Context::default();
    app.model.bpm = tempo(127);
    app.copy_now();
    for name in [
        "settings.json",
        "instruments.json",
        ".instruments.json.lock",
        "last-session.json",
        "recovery.json",
        "recovery-session.json",
        "recovery.lock",
        "Recovery-Kept.json",
        "recovery-kept-2.json",
    ] {
        let path = data.join(name);
        let before = std::fs::read(&path).ok();
        answer(&host, path.clone());
        assert!(!app.save_as(&ctx), "{name}");
        assert!(app.is_edited());
        for format in Export::ALL {
            answer(&host, path.clone());
            app.request_export(format, &ctx);
            assert!(app.export.is_none(), "{name}");
        }
        assert_eq!(std::fs::read(&path).ok(), before);
    }
    for name in [
        "recovery-kept-1.json",
        "recovery-kept-02.json",
        "recovery-kept-100.json",
    ] {
        assert!(!storage::reserved(&data.join(name), Some(&data)));
    }
    assert!(app.save_to(&dir.path().join("settings.json")));
    Ok(())
}

#[cfg(unix)]
#[test]
fn aliases_of_the_recovery_file_are_reserved_too() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir()?;
    let data = dir.path().join("Syzygy");
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.clone());
    let mut app = DrumApp::new(Box::new(fake::FakeHost(Rc::clone(&host))));
    let ctx = egui::Context::default();
    app.model.bpm = tempo(127);
    app.copy_now();
    let copy = data.join("recovery.json");
    let song = dir.path().join("song.json");
    let folder = dir.path().join("music");
    symlink(&copy, &song)?;
    symlink(&data, &folder)?;
    for path in [
        song,
        folder.join("recovery.json"),
        data.join("../Syzygy/recovery.json"),
    ] {
        answer(&host, path.clone());
        assert!(!app.save_as(&ctx));
        assert!(app.is_edited());
        answer(&host, path);
        app.request_export(Export::Midi, &ctx);
        assert!(app.export.is_none());
        assert_eq!(storage::load(&copy)?, app.model);
    }
    let delayed = dir.path().join("export.mid");
    answer(&host, delayed.clone());
    app.request_export(Export::Midi, &ctx);
    symlink(&copy, &delayed)?;
    fake::run_jobs(&host);
    assert!(app.collect_export());
    assert_eq!(storage::load(&copy)?, app.model);

    // The app's own name can be the link, too.
    let target = dir.path().join("outside.json");
    answer(&host, target.clone());
    app.request_export(Export::Midi, &ctx);
    assert!(app.export.is_some());
    std::fs::rename(&copy, &target)?;
    symlink(&target, &copy)?;
    // The export worker must recheck even if it cannot list the folder.
    let permissions = std::fs::metadata(&data)?.permissions();
    std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o300))?;
    fake::run_jobs(&host);
    let refused = app.collect_export();
    let saved = app.save_to(&target);
    std::fs::set_permissions(&data, permissions)?;
    assert!(refused);
    assert!(!saved);
    answer(&host, target.clone());
    app.request_export(Export::Midi, &ctx);
    assert!(app.export.is_none());
    assert_eq!(storage::load(&copy)?, app.model);
    app.open_from(&target);
    assert_eq!(app.save_point.path(), None);
    assert!(app.is_edited());
    let library = dir.path().join("library.json");
    std::fs::write(&library, b"[]")?;
    symlink(&library, data.join("instruments.json"))?;
    assert!(!app.save_to(&dir.path().join(".library.json.lock")));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_new_song_cannot_become_the_target_of_a_recovery_link() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let data = dir.path().join("Syzygy");
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.clone());
    let mut app = DrumApp::new(Box::new(fake::FakeHost(Rc::clone(&host))));
    std::fs::create_dir_all(&data)?;
    std::os::unix::fs::symlink("../next.json", data.join("recovery.json"))?;
    let song = dir.path().join("next.json");
    assert!(!app.save_to(&song));
    answer(&host, song.clone());
    app.request_export(Export::Midi, &egui::Context::default());
    assert!(app.export.is_none());
    assert!(!song.exists());
    Ok(())
}

#[test]
fn reopening_retires_buttons_even_when_the_same_edits_are_available() -> Result<(), Box<dyn Error>>
{
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("take.json");
    let (mut h, menu, output, host) = with_menu();
    for label in ["Track 1 mute", "Track 2 mute", "Undo"] {
        h.get_by_label(label).click_accesskit();
        h.run();
    }
    answer(&host, path.clone());
    menu.send(MenuAction::Save)?;
    h.run();
    let saved = std::fs::read(&path)?;
    let labels = [
        "Open…",
        "Save",
        "Save as…",
        "Export MIDI…",
        "Export WAV…",
        "Export overview…",
        "Undo",
        "Redo",
        "Play",
        "Add track",
        "New instrument",
    ];
    let stale = labels.map(|label| delayed_click(h.get_by_label(label)));
    answer(&host, path.clone());
    menu.send(MenuAction::Open)?;
    h.run();
    for label in ["Track 1 mute", "Track 2 mute", "Undo"] {
        h.get_by_label(label).click_accesskit();
        h.run();
    }
    let edited = h.state().model.clone();
    assert!(h.state().is_edited());
    assert!(h.state().history.can_undo() && h.state().history.can_redo());
    host.borrow_mut().asked.clear();
    output.borrow_mut().calls.clear();
    for (label, event) in labels.into_iter().zip(stale) {
        h.event(event);
        h.run();
        assert_eq!(h.state().pending_action(), None, "{label}");
        assert_eq!(std::fs::read(&path)?, saved, "{label}");
        assert!(host.borrow().asked.is_empty(), "{label}");
        assert_eq!(h.state().model, edited, "{label}");
        assert!(!calls(&output).contains(&Call::Play), "{label}");
        assert!(!egui::Popup::is_any_open(&h.ctx), "{label}");
    }
    h.get_by_label("Save").click_accesskit();
    h.run();
    assert_eq!(storage::load(&path)?, edited);
    h.get_by_label("Play").click_accesskit();
    h.run();
    assert!(calls(&output).contains(&Call::Play));
    Ok(())
}

#[test]
fn opening_retires_buttons_held_on_the_previous_pattern() -> Result<(), Box<dyn Error>> {
    use super::test_support::mouse_button;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    for label in ["Play", "Add track", "Export MIDI…"] {
        let (mut h, menu, output, host) = with_menu();
        h.run();
        // Three passes of the harness take longer than a normal click.
        h.ctx
            .options_mut(|opt| opt.input_options.max_click_duration = 5.0);
        let mut next = h.state().model.clone();
        next.bpm = tempo(137);
        storage::save(&path, &next)?;
        let at = h.get_by_label(label).rect().center();
        h.input_mut()
            .events
            .extend([egui::Event::PointerMoved(at), mouse_button(at, true)]);
        h.step();
        answer(&host, path.clone());
        menu.send(MenuAction::Open)?;
        h.step();
        assert_eq!(h.state().model, next);
        h.input_mut().events.push(mouse_button(at, false));
        h.run();
        assert_eq!(h.state().model, next, "{label}");
        assert_eq!(host.borrow().asked, [FileRequest::OpenPattern], "{label}");
        assert!(!calls(&output).contains(&Call::Play), "{label}");
    }
    Ok(())
}

#[test]
fn opening_expires_other_requests_from_the_same_pass() -> Result<(), Box<dyn Error>> {
    use syzygy_document::instrument::kit::Preset;
    use syzygy_engine::Instrument;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    let (mut h, menu, output, host) = with_menu();
    h.run();
    let mut next = h.state().model.clone();
    next.bpm = tempo(137);
    storage::save(&path, &next)?;
    answer(&host, path);
    menu.send(MenuAction::TogglePlay)?;
    menu.send(MenuAction::Open)?;
    menu.send(MenuAction::NewInstrument(Preset::first(Instrument::Snare)))?;
    menu.send(MenuAction::Export(Export::Wav))?;
    let save = delayed_click(h.get_by_label("Save as…"));
    h.input_mut().events.push(save);
    h.run();
    assert_eq!(h.state().model, next);
    assert_eq!(host.borrow().asked, [FileRequest::OpenPattern]);
    assert!(!calls(&output).contains(&Call::Play));
    Ok(())
}

#[test]
fn a_new_instrument_choice_cannot_follow_open_in_the_same_pass() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    let (mut h, menu, _, host) = with_menu();
    h.run();
    let mut next = h.state().model.clone();
    next.bpm = tempo(137);
    storage::save(&path, &next)?;
    for item in ["New instrument", "Tom presets"] {
        h.get_by_label(item).click_accesskit();
        h.run();
    }
    let choice = delayed_click(h.get_by_label("Tom · High · Centre"));
    answer(&host, path);
    menu.send(MenuAction::Open)?;
    h.input_mut().events.push(choice);
    h.run();
    assert_eq!(h.state().model, next);
    assert!(!h.state().history.can_undo());
    Ok(())
}

#[test]
fn a_refused_play_expires_when_its_pattern_is_reopened() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    let (mut h, menu, output, host) = with_menu();
    h.run();
    assert!(h.state_mut().save_to(&path));
    output.borrow_mut().queue = Queue::Full(1);
    menu.send(MenuAction::TogglePlay)?;
    h.step();
    assert!(!calls(&output).contains(&Call::Play));
    answer(&host, path);
    menu.send(MenuAction::Open)?;
    h.run();
    assert!(!calls(&output).contains(&Call::Play));
    h.get_by_label("Play").click_accesskit();
    h.run();
    assert_eq!(
        calls(&output).iter().filter(|c| **c == Call::Play).count(),
        1
    );
    Ok(())
}

#[test]
fn a_file_action_survives_opening_the_metronome_settings() {
    let (mut h, _, _, host) = with_menu();
    h.run();
    let save = delayed_click(h.get_by_label("Save as…"));
    h.get_by_label("Metronome").click_accesskit();
    h.run();
    h.event(save);
    h.run();
    assert_eq!(host.borrow().asked, [FileRequest::SavePattern]);
}

#[test]
fn opening_drops_deferred_pattern_actions_but_keeps_quit() -> Result<(), Box<dyn Error>> {
    use super::test_support::key_down;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    let (mut h, menu, output, host) = with_menu();
    h.run();
    let mut next = h.state().model.clone();
    next.bpm = tempo(137);
    storage::save(&path, &next)?;
    answer(&host, path);
    menu.send(MenuAction::SaveAs)?;
    menu.send(MenuAction::TogglePlay)?;
    menu.send(MenuAction::Quit)?;
    let open = delayed_click(h.get_by_label("Open…"));
    h.input_mut().events.extend([key_down(egui::Key::A), open]);
    h.step();
    assert_eq!(h.state().model, next);
    h.step();
    assert_eq!(host.borrow().asked, [FileRequest::OpenPattern]);
    assert!(!calls(&output).contains(&Call::Play));
    assert!(window_commands(&h).contains(&egui::ViewportCommand::Close));
    Ok(())
}

#[test]
fn an_accepted_play_can_still_be_stopped_after_opening() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("other.json");
    let (mut h, menu, output, host) = with_menu();
    h.run();
    storage::save(&path, &h.state().model)?;
    menu.send(MenuAction::TogglePlay)?;
    h.step();
    assert_eq!(calls(&output), [Call::Play]);
    answer(&host, path);
    menu.send(MenuAction::Open)?;
    h.run();
    h.get_by_label("Stop").click_accesskit();
    h.run();
    assert_eq!(calls(&output).last(), Some(&Call::Stop));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_refused_save_stays_refused_through_recovery_and_shutdown() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let data = dir.path().join("Syzygy");
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(data.clone());
    let mut app = DrumApp::new(Box::new(fake::FakeHost(Rc::clone(&host))));
    let ctx = egui::Context::default();
    let song = dir.path().join("song.json");
    app.model.bpm = tempo(105);
    assert!(app.save_to(&song));
    let before = std::fs::read(&song)?;
    std::os::unix::fs::symlink(&song, data.join("recovery.json"))?;
    app.model.bpm = tempo(155);
    assert!(!app.save(&ctx));
    assert!(app.is_edited());
    assert!(status_text(&app)?.contains("Did not save"));
    assert_eq!(std::fs::read(&song)?, before);
    app.keep_copy(&ctx);
    fake::advance(&host, syzygy_document::recovery::COPY_DELAY);
    app.keep_copy(&ctx);
    assert_eq!(storage::load(&song)?.bpm, tempo(105));
    assert_eq!(std::fs::read(&song)?, before);
    assert!(app.copy.is_failing());
    assert!(!app.copy.can_offer(&app.model));
    app.keep_for_next_launch();
    assert_eq!(std::fs::read(&song)?, before);
    assert!(data.join("recovery.json").is_symlink());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_readable_lock_still_excludes_writers_in_a_shared_folder() -> Result<(), Box<dyn Error>> {
    use std::fs::{File, Permissions, set_permissions};
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("lesson.json");
    let lock = dir.path().join(".lesson.json.lock");
    let mut app = quiet();
    assert!(app.save_to(&path));
    let before = std::fs::read(&path)?;
    set_permissions(&lock, Permissions::from_mode(0o444))?;
    let other = File::open(&lock)?;
    other.try_lock()?;
    let ctx = egui::Context::default();
    app.model.bpm = tempo(123);
    assert!(!app.save(&ctx));
    assert!(status_text(&app)?.contains("another window"));
    assert_eq!(std::fs::read(&path)?, before);
    other.unlock()?;
    assert!(app.save(&ctx));
    assert_eq!(storage::load(&path)?.bpm, tempo(123));
    Ok(())
}
