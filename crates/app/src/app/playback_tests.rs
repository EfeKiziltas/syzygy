//! Tests of what the audio thread is given and when.

use std::error::Error;
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::{Arrangement, EqSettings, SoundSet, StripSettings, Transport};
use syzygy_engine::{Instrument, Step, Tempo};

use super::DrumApp;
use super::closing::Offer;
use super::playback::Sounds;
use super::redraw::{Activity, FRAME_INTERVAL, MAX_WAIT};
use super::test_support::{
    Change, activity, age, calls, export, fresh_sound, harness, harness_for, has_arrangement,
    mouse_button, quiet, quiet_with_host, refused_export, replace_wav, silent, silent_with_host,
    sound_text, space_bar, status_text, tempo, with_menu, with_quieter_ride, with_sound, write_wav,
};
use crate::audio_link::{Command, RETRY_INTERVAL};
use crate::fake::{self, Call, FakeHost, Queue, SharedHost, SharedOutput};
use crate::menu::{Export, MenuAction};
use syzygy::notice::{Level, Topic};
use syzygy_document::arrangement::Snapshot;
use syzygy_document::exports::EXPORT_SAMPLE_RATE;
use syzygy_document::fixtures::four_tracks;
use syzygy_document::instrument::kit::Kit;
use syzygy_document::model::{Model, SoundChoice, StripChoice};
use syzygy_document::volume::Volume;

/// The first sound of the ride, which the first track plays.
fn ride(sample_rate: u32) -> SoundSet {
    let rides = Kit::shipped().sounds(Instrument::Ride);
    rides.get(0).design.sounds(sample_rate)
}

#[test]
fn every_track_has_a_sound_drop_down() {
    let harness = harness();
    harness.get_by_label("Track 1 sound");
    harness.get_by_label("Track 4 sound");
}

#[test]
fn choosing_a_builtin_sound_changes_the_model_and_sends_it() -> Result<(), Box<dyn Error>> {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.get_by_label("Track 1 sound").click();
    harness.run();
    harness.get_by_label("Ride · Bow · Dark").click();
    harness.run();
    let ride = harness.state().model.rows.first().ok_or("no ride row")?;
    assert_eq!(ride.sound, SoundChoice::builtin(1));
    assert!(
        matches!(
            calls(&output).as_slice(),
            [Call::Arrangement(_), Call::Strike(0, Step::Accent)]
        ),
        "the new sound is sent, and heard once"
    );
    Ok(())
}

#[test]
fn changing_the_master_in_the_window_sends_it() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.state_mut().model.master.set_eq(3, 0, -3);
    harness.run();
    output.borrow_mut().calls.clear();
    harness.run();
    assert_eq!(calls(&output), Vec::new());
    // The Reset button is a change made through the window.
    harness.get_by_label("Reset master equalizer").click();
    harness.run();
    assert_eq!(calls(&output), vec![Call::Master(StripSettings::NEUTRAL)]);
}

#[test]
fn play_without_audio_does_nothing() {
    let mut harness = harness();
    harness.get_by_label("Play").click();
    harness.run();
    assert_eq!(harness.state().model.rows.len(), 4);
    harness.get_by_label("Play");
}

#[test]
fn audio_error_is_shown() {
    let mut harness = harness_for(silent());
    harness.run();
    harness.get_by_label_contains("no audio output device available");
}

/// Whether something of the model has not been given to the audio thread.
fn is_pending(app: &DrumApp) -> bool {
    app.audio.pending(&app.wanted())
}

#[test]
fn a_custom_wav_replaces_the_builtin_sound_of_its_track() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let path = write_wav(directory.path(), "hit.wav")?;
    let (mut app, _output, _host) = with_sound();
    app.send_changes();
    let (before, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    assert_eq!(problems, Vec::new());

    app.set_custom_sound(0, path.clone());
    assert!(!has_arrangement(&app));
    assert_eq!(
        app.model.rows.first().map(|row| row.sound.clone()),
        Some(SoundChoice::file(path))
    );
    let (after, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    assert_eq!(problems, Vec::new());
    assert_eq!(after.sounds().len(), 4);
    let first = after.sound(0).ok_or("no sound")?;
    assert_eq!(first.frames(), 5);
    assert_ne!(Some(first), before.sound(0));
    // The other tracks keep their sounds, and keep the same buffers.
    for track in 1..4 {
        let (old, new) = (before.sound(track), after.sound(track));
        assert!(old.zip(new).is_some_and(|(a, b)| a.is_same(b)));
    }
    Ok(())
}

/// A WAV takes about 2 MB, so a sound that nobody uses is let go at the next
/// rebuild and not kept until the program ends.
#[test]
fn sounds_that_no_track_uses_any_more_are_dropped_from_the_cache() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let first = write_wav(directory.path(), "one.wav")?;
    let second = write_wav(directory.path(), "two.wav")?;
    let (mut app, _output, _host) = with_sound();
    app.set_custom_sound(0, first);
    app.set_custom_sound(1, second.clone());
    assert!(!app.send_changes());
    assert_eq!(app.library.cached_files(), 2);

    // Track 1 goes back to a built-in sound: its file is not needed.
    app.model.set_sound(1, SoundChoice::builtin(0));
    assert!(!app.send_changes());
    assert_eq!(app.library.cached_files(), 1);

    // Replacing the whole model (as opening a file does) frees the rest.
    app.model = four_tracks();
    assert!(!app.send_changes());
    assert_eq!(app.library.cached_files(), 0);
    // A file that is used again is simply read again.
    app.set_custom_sound(0, second);
    let (arrangement, problems) =
        app.resolve_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    assert_eq!(problems, Vec::new());
    assert_eq!(arrangement.sound(0).map(SoundSet::frames), Some(5));
    Ok(())
}

/// The arrangement the app builds must mark own-tempo tracks, or changing the
/// master tempo moves them: their strokes landed on other steps, and during a
/// drag of the tempo some doubled and some vanished.
#[test]
fn changing_the_master_tempo_does_not_disturb_a_track_with_its_own_tempo()
-> Result<(), Box<dyn Error>> {
    use syzygy_audio::Sequencer;

    const RATE: u32 = 8_000;
    // One track on its own 120 bpm; the master tempo is the thing that moves.
    let render = |changes: &[(usize, u16)]| -> Result<Vec<f32>, Box<dyn Error>> {
        let mut app = quiet();
        app.model.rows.truncate(1);
        app.model.set_notation(0, "Xx.gx");
        app.model.bpm = tempo(100);
        app.model.set_own_bpm(0, Some(tempo(120)));
        let mut sequencer = Sequencer::new(RATE, Tempo::new(100)?);
        let _ =
            sequencer.set_arrangement(app.resolve_arrangement(&Snapshot::of(&app.model), RATE).0);
        sequencer.play();
        let mut out = Vec::new();
        let mut done = 0;
        for &(frame, bpm) in changes.iter().chain(&[(24_000, 100)]) {
            let mut block = vec![0.0; frame - done];
            sequencer.render(&mut block);
            out.extend(block);
            done = frame;
            // What `send_changes` does when the tempo box changes.
            app.model.bpm = tempo(bpm);
            let _ = sequencer
                .set_arrangement(app.resolve_arrangement(&Snapshot::of(&app.model), RATE).0);
            sequencer.set_tempo(Tempo::new(bpm)?);
        }
        Ok(out)
    };
    let steady = render(&[])?;
    let moved = render(&[(5_000, 200), (9_001, 37), (15_555, 400), (20_000, 20)])?;
    assert!(steady.iter().any(|sample| sample.abs() > 0.1));
    // Bit for bit: the track neither moved nor repeated nor lost a stroke.
    assert_eq!(steady, moved);
    Ok(())
}

#[test]
fn a_missing_custom_sound_falls_back_and_says_so() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let mut app = quiet();
    app.model.set_sound(0, SoundChoice::builtin(1));
    let dark = Kit::shipped().sounds(Instrument::Ride).get(1);
    assert_eq!(dark.name.as_str(), "Dark");
    app.set_custom_sound(0, directory.path().join("gone.wav"));
    let arrangement = app.build_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    assert_eq!(
        arrangement.sound(0),
        Some(&dark.design.sounds(EXPORT_SAMPLE_RATE))
    );
    assert_eq!(arrangement.sounds().len(), 4);
    assert!(sound_text(&app)?.starts_with("could not read gone.wav"));
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    assert_eq!(app.shown().map(|s| s.level), Some(Level::Warning));
    Ok(())
}

#[test]
fn play_tries_a_sound_file_that_failed_again() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, output, _host) = with_sound();
    app.set_custom_sound(0, directory.path().join("hit.wav"));
    app.send_changes();
    assert!(matches!(app.sounds, Sounds::StandIn(_)));
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    write_wav(directory.path(), "hit.wav")?;
    output.borrow_mut().calls.clear();

    app.toggle_play();
    let sent = calls(&output);
    // The sounds go first, then Play.
    let arrangement = sent
        .first()
        .and_then(Call::arrangement)
        .ok_or("no arrangement was sent")?;
    assert_eq!(sent.last(), Some(&Call::Play));
    let rate = output.borrow().sample_rate;
    assert_ne!(arrangement.sound(0).ok_or("no sound")?, &ride(rate));
    assert_eq!(app.sounds, Sounds::AsChosen);
    // The warning about the file is gone with its cause.
    assert_eq!(app.shown(), None);

    // Let the first Play reach the device, then stop it.
    output.borrow_mut().transport = Transport::Playing;
    app.toggle_play();
    assert_eq!(calls(&output).last(), Some(&Call::Stop));
    // With every sound in order, Play sends nothing but itself.
    output.borrow_mut().calls.clear();
    output.borrow_mut().transport = Transport::Stopped;
    app.toggle_play();
    assert_eq!(calls(&output), vec![Call::Play]);
    Ok(())
}

#[test]
fn a_status_about_something_else_stays_when_the_sound_is_back() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, _output, _host) = with_sound();
    app.set_custom_sound(0, directory.path().join("hit.wav"));
    app.send_changes();
    write_wav(directory.path(), "hit.wav")?;
    app.tell(Ok("Saved".to_owned()));
    app.toggle_play();
    assert_eq!(app.sounds, Sounds::AsChosen);
    assert_eq!(status_text(&app)?, "Saved");
    Ok(())
}

#[test]
fn a_dismissed_warning_about_a_sound_comes_back_only_when_it_is_asked_for()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let gone = directory.path().join("gone.wav");
    let (mut app, _output, _host) = with_sound();
    app.set_custom_sound(0, gone.clone());
    app.send_changes();
    let pattern = directory.path().join("pattern.json");
    assert!(app.save_to(&pattern));
    let asks: [&dyn Fn(&mut DrumApp); 4] = [
        &|app| app.toggle_play(),
        &|app| app.set_custom_sound(0, gone.clone()),
        &|app| app.open_from(&pattern),
        &|app| {
            app.recovered = Some(app.model.clone());
            app.settle_offer(Offer::Restore);
        },
    ];
    for ask in asks {
        app.notices.take(Topic::Sounds).ok_or("no warning")?;
        // An edit has the arrangement built again, with the same wrong.
        app.model.cycle_step(1, 1);
        app.send_changes();
        assert!(sound_text(&app).is_err());
        ask(&mut app);
        app.send_changes();
        assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    }
    Ok(())
}

#[test]
fn a_warning_that_was_asked_for_is_shown_beside_a_file_error() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, output, _host) = with_sound();
    app.set_custom_sound(0, directory.path().join("gone.wav"));
    app.send_changes();
    // Play tries the file again: the same warning, and it is shown.
    app.tell(Err("Could not save loop.json".to_owned()));
    app.toggle_play();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    // So is the same warning about a file that was picked.
    app.tell(Err("Could not save loop.json".to_owned()));
    app.set_custom_sound(0, directory.path().join("gone.wav"));
    app.send_changes();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));

    // And a refused arrangement that has more to say when it is built again.
    output.borrow_mut().queue = Queue::Full(1);
    app.audio.forget_arrangement();
    assert!(app.send_changes());
    app.tell(Err("Could not save loop.json".to_owned()));
    app.model
        .set_sound(1, SoundChoice::file(directory.path().join("lost.wav")));
    app.send_changes();
    assert!(sound_text(&app)?.starts_with("2 sound files could not be loaded"));
    Ok(())
}

#[test]
fn a_warning_about_another_file_of_the_same_name_is_news() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let first = directory.path().join("kit-a").join("kick.wav");
    let second = directory.path().join("kit-b").join("kick.wav");
    let (mut app, output, host) = with_sound();
    app.model.set_sound(0, SoundChoice::file(first.clone()));
    app.send_changes();
    app.model.set_sound(0, SoundChoice::file(second));
    // The audio thread has no room while the export is refused, nor after.
    output.borrow_mut().queue = Queue::Full(2);
    let exported = directory.path().join("loop.wav");
    export(&mut app, &host, Export::Wav, &exported);
    assert!(app.send_changes());
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));

    // Undo: the other file, which reads the same in the warning.
    app.model.set_sound(0, SoundChoice::file(first));
    app.send_changes();
    assert!(sound_text(&app)?.ends_with("using a synthesised sound instead"));
    Ok(())
}

#[test]
fn the_last_arrangement_again_reports_what_changed_in_a_file() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let missing = directory.path().join("hit.wav");
    let (mut app, output, _host) = refused_export(directory.path(), missing.clone())?;
    // The file is there now, but is no sound: the same file, another problem.
    std::fs::write(&missing, b"not a sound")?;
    age(&missing)?;
    output.borrow_mut().failed = true;
    let now = app.host.now();
    app.host = Box::new(FakeHost(fake::host([Ok(fake::output())])));
    app.audio
        .reconnect_if_needed(app.host.as_mut(), app.model.bpm, now);
    app.send_changes();
    assert!(sound_text(&app)?.contains("hit.wav"));
    Ok(())
}

#[test]
fn play_waits_for_sounds_that_the_audio_thread_did_not_take() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, output, host) = with_sound();
    app.set_custom_sound(0, directory.path().join("hit.wav"));
    app.send_changes();
    write_wav(directory.path(), "hit.wav")?;
    output.borrow_mut().calls.clear();

    // The queue refuses the sounds: Play is not sent ahead of them.
    output.borrow_mut().queue = Queue::Full(1);
    app.toggle_play();
    assert_eq!(calls(&output), vec![]);
    assert!(!has_arrangement(&app));

    // Still full at the next try: Play goes on waiting.
    output.borrow_mut().queue = Queue::Full(1);
    let now = host.borrow().clock;
    retry_any(&mut app, now);
    assert_eq!(calls(&output), vec![]);
    // Not before the next try is due.
    retry_any(&mut app, now);
    assert_eq!(calls(&output), vec![]);

    // Once there is room, the sounds go first and Play after them.
    retry_any(&mut app, now + RETRY_INTERVAL);
    let sent = calls(&output);
    assert!(sent.first().and_then(Call::arrangement).is_some());
    assert_eq!(sent.last(), Some(&Call::Play));
    assert_eq!(sent.len(), 2);

    // A Stop that was not taken never waits for the sounds.
    app.audio.forget_arrangement();
    app.audio.hold(Command::Stop, now);
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().calls.clear();
    retry_any(&mut app, now);
    assert_eq!(calls(&output), vec![Call::Stop]);
    Ok(())
}

/// Whether a command is the one that carries a certain change.
type IsThe = fn(&Call) -> bool;

fn mute_the_first_track(app: &mut DrumApp) {
    for row in app.model.rows.iter_mut().take(1) {
        row.muted = true;
    }
}

/// Sends the command that waits again, whichever it is, as a frame does.
fn retry_any(app: &mut DrumApp, now: Instant) {
    app.retry_stop(now);
    if app.audio.due(Command::Play, now) {
        app.deliver_frame(&app.wanted(), false, syzygy::focus::Press::None, now);
    }
}

fn slow_down(app: &mut DrumApp) {
    app.model.bpm = tempo(73);
}

fn turn_the_master_down(app: &mut DrumApp) {
    app.model.master.volume = Volume::clamped(40);
}

fn add_a_track(app: &mut DrumApp) {
    app.model.add_row();
}

#[test]
fn play_waits_for_any_change_that_the_audio_thread_did_not_take() {
    let changes: [(Change, IsThe); 4] = [
        (mute_the_first_track, |call| {
            matches!(call, Call::TrackStrip(0, _))
        }),
        (slow_down, |call| *call == Call::Tempo(73)),
        (turn_the_master_down, |call| matches!(call, Call::Master(_))),
        (add_a_track, |call| call.arrangement().is_some()),
    ];
    for (change, is_the_change) in changes {
        let (mut app, output, host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        change(&mut app);

        output.borrow_mut().queue = Queue::Full(1);
        app.toggle_play();
        assert_eq!(calls(&output), vec![]);
        // Still full at the next try: Play goes on waiting.
        output.borrow_mut().queue = Queue::Full(1);
        let now = host.borrow().clock;
        retry_any(&mut app, now);
        assert_eq!(calls(&output), vec![]);

        retry_any(&mut app, now + RETRY_INTERVAL);
        let sent = calls(&output);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent.first().is_some_and(is_the_change), "{sent:?}");
        assert_eq!(sent.last(), Some(&Call::Play));

        // The frame of the change was refused, and there is room again when
        // Play is pressed: the change still goes first, at once.
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        change(&mut app);
        output.borrow_mut().queue = Queue::Full(1);
        app.send_changes();
        app.toggle_play();
        let sent = calls(&output);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert!(sent.first().is_some_and(is_the_change), "{sent:?}");
        assert_eq!(sent.last(), Some(&Call::Play));
    }
}

#[test]
fn a_change_made_while_play_waits_is_sent_before_it() {
    let (mut app, output, host) = with_sound();
    app.send_changes();
    output.borrow_mut().calls.clear();
    mute_the_first_track(&mut app);
    output.borrow_mut().queue = Queue::Full(1);
    app.toggle_play();

    slow_down(&mut app);
    let now = host.borrow().clock;
    retry_any(&mut app, now);
    let sent = calls(&output);
    assert!(
        matches!(
            sent.as_slice(),
            [Call::Tempo(73), Call::TrackStrip(0, _), Call::Play]
        ),
        "{sent:?}"
    );
}

#[test]
fn a_refused_stop_does_not_wait_for_pending_changes() {
    let (mut app, output, host) = with_sound();
    app.send_changes();
    output.borrow_mut().transport = Transport::Playing;
    output.borrow_mut().calls.clear();
    output.borrow_mut().queue = Queue::Full(1);
    app.toggle_play();
    slow_down(&mut app);
    retry_any(&mut app, host.borrow().clock);
    assert_eq!(calls(&output), vec![Call::Stop]);
}

#[test]
fn a_problem_that_is_not_a_full_queue_does_not_hold_play_back() {
    let (mut app, output, _host) = with_sound();
    output.borrow_mut().queue = Queue::Broken;
    app.toggle_play();
    // Play was tried at once, and nothing is left waiting.
    assert!(app.audio.retry_wait(Instant::now()).is_none());
    assert!(app.audio.error().is_some());
}

#[test]
fn picking_a_loaded_sound_file_again_keeps_what_is_ringing() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "ride.wav")?;
    let (mut app, output, _host) = with_sound();
    let rate = output.borrow().sample_rate;
    app.set_custom_sound(0, sound.clone());
    app.send_changes();
    let first = fresh_sound(&sound, rate)?;
    let sent_sound = |output: &SharedOutput, track| {
        let sent = calls(output);
        let arrangement = sent.iter().rev().find_map(Call::arrangement)?;
        arrangement.sound(track).cloned()
    };
    let ringing = sent_sound(&output, 0).ok_or("no sound was sent")?;
    assert_eq!(ringing, first);

    // For another track, and for its own track once more: the file is
    // read again, and every track that uses it keeps the very same buffer,
    // on which the audio thread lets a sound ring on.
    for row in [1, 0] {
        output.borrow_mut().calls.clear();
        let reads = app.library.reads();
        app.set_custom_sound(row, sound.clone());
        assert_eq!(app.library.reads(), reads + 1);
        app.send_changes();
        for track in [0, row] {
            let now = sent_sound(&output, track).ok_or("no sound was sent")?;
            assert!(now.is_same(&ringing));
        }
    }

    // Another take in the file, picked again: that one is played.
    replace_wav(&sound)?;
    app.set_custom_sound(0, sound.clone());
    app.send_changes();
    let now = sent_sound(&output, 0).ok_or("no sound was sent")?;
    assert_ne!(now, ringing);
    assert_eq!(now, fresh_sound(&sound, rate)?);
    Ok(())
}

#[test]
fn a_missing_file_on_two_tracks_is_one_problem() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let mut app = quiet();
    app.set_custom_sound(0, directory.path().join("gone.wav"));
    app.set_custom_sound(2, directory.path().join("gone.wav"));
    let _ = app.build_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    let one = status_text(&app)?.to_owned();
    assert!(one.starts_with("could not read gone.wav"), "{one}");
    assert!(
        one.ends_with("; using a synthesised sound instead"),
        "{one}"
    );

    // A file of the same name in another folder is another file, although
    // what is said about it reads the same.
    let elsewhere = directory.path().join("other");
    std::fs::create_dir(&elsewhere)?;
    app.set_custom_sound(1, elsewhere.join("gone.wav"));
    let _ = app.build_arrangement(&Snapshot::of(&app.model), EXPORT_SAMPLE_RATE);
    assert!(
        sound_text(&app)?.starts_with("2 sound files could not be loaded"),
        "{}",
        status_text(&app)?
    );
    Ok(())
}

// ---- the sound output --------------------------------------------------

#[test]
fn the_app_opens_the_sound_output_at_the_default_tempo() {
    let host = fake::host([Ok(fake::output())]);
    let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
    assert_eq!(
        host.borrow().open_attempts,
        vec![Model::default().bpm.bpm()]
    );
    assert!(app.audio.has_output());
    assert!(app.audio.error().is_none());
    assert!(app.audio.notice().is_none());
}

#[test]
fn without_a_sound_output_the_window_says_why() {
    let app = silent();
    assert!(!app.audio.has_output());
    assert_eq!(
        app.audio.notice().as_deref(),
        Some("No sound: no audio output device available. You can still edit patterns.")
    );
}

#[test]
fn the_first_frame_sends_everything_and_later_frames_nothing() -> Result<(), Box<dyn Error>> {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    let sent = calls(&output);
    assert_eq!(sent.len(), 3);
    let expected = harness.state().model.pattern();
    assert!(matches!(
        sent.first(),
        Some(Call::Arrangement(arrangement)) if *arrangement.pattern() == expected
    ));
    assert_eq!(sent.get(1), Some(&Call::Tempo(100)));
    assert_eq!(sent.get(2), Some(&Call::Master(StripSettings::NEUTRAL)));
    // The sounds are made at the output's rate (44.1 kHz here).
    let arrangements: Vec<&Arrangement> = sent.iter().filter_map(Call::arrangement).collect();
    assert_eq!(arrangements.len(), 1);
    let arrangement = arrangements.first().ok_or("no arrangement")?;
    assert_eq!(arrangement.sound(0), Some(&ride(44_100)));

    harness.step();
    harness.step();
    assert_eq!(calls(&output).len(), 3);
    Ok(())
}

#[test]
fn editing_sends_only_what_changed() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    // A tempo change sends the tempo and nothing else, however the model
    // came to change.
    harness.state_mut().model.bpm = tempo(133);
    harness.step();
    assert_eq!(calls(&output), vec![Call::Tempo(133)]);
    output.borrow_mut().calls.clear();

    // A pattern change sends the pattern, built for the new tempo.
    harness.get_by_label("Track 2 step 3: rest").click();
    harness.step();
    harness.step();
    let sent = calls(&output);
    assert_eq!(sent.len(), 1);
    let expected = harness.state().model.pattern();
    assert!(matches!(
        sent.first(),
        Some(Call::Arrangement(arrangement)) if *arrangement.pattern() == expected
    ));
    output.borrow_mut().calls.clear();

    // A master change sends the master settings.
    harness.state_mut().model.master.set_eq(3, 0, -3);
    harness.step();
    assert_eq!(
        calls(&output),
        vec![Call::Master(StripSettings::new(
            1.0,
            EqSettings::new(3.0, 0.0, -3.0)
        ))]
    );
}

#[test]
fn a_strip_change_sends_only_that_strip_not_an_arrangement() -> Result<(), Box<dyn Error>> {
    let (app, output, _host) = with_quieter_ride()?;
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    // A drag on a track's volume slider.
    harness
        .get_by_label("Track 2 volume")
        .set_value_accesskit(50.0);
    harness.step();
    harness.step();
    let expected = StripSettings::new(0.25, EqSettings::FLAT);
    assert_eq!(calls(&output), vec![Call::TrackStrip(1, expected)]);
    assert!(!is_pending(harness.state()));
    output.borrow_mut().calls.clear();

    // The master's volume and equalizer too.
    harness
        .get_by_label("Master volume")
        .set_value_accesskit(0.0);
    harness.step();
    harness.step();
    assert_eq!(
        calls(&output),
        vec![Call::Master(StripSettings::new(0.0, EqSettings::FLAT))]
    );
    output.borrow_mut().calls.clear();

    // A track's equalizer, set from the folded-away section.
    harness.get_by_label("Track 1 equalizer").click();
    harness.run();
    output.borrow_mut().calls.clear();
    harness
        .get_by_label("Track 1 equalizer high")
        .set_value_accesskit(-4.0);
    harness.step();
    harness.step();
    // The ride starts at volume 80, and the gain is the square of that.
    let shaped = StripSettings::new(0.8 * 0.8, EqSettings::new(0.0, 0.0, -4.0));
    assert_eq!(calls(&output), vec![Call::TrackStrip(0, shaped)]);
    Ok(())
}

#[test]
fn a_new_arrangement_carries_every_strip_and_clears_the_pending_ones() -> Result<(), Box<dyn Error>>
{
    let (mut app, output, _host) = with_quieter_ride()?;
    app.send_changes();
    // A strip on its own that the audio thread has no room for waits.
    app.model.rows.get_mut(2).ok_or("no row")?.strip =
        StripChoice::new(60, syzygy_document::model::EqChoice::new(1, 2, 3));
    let expected = StripSettings::new(0.36, EqSettings::new(1.0, 2.0, 3.0));
    output.borrow_mut().queue = Queue::Full(1);
    assert!(app.send_changes());
    assert!(is_pending(&app));
    output.borrow_mut().calls.clear();
    // Then the pattern changes too.
    app.model.remove_row(3);
    app.send_changes();
    let sent = calls(&output);
    assert_eq!(sent.len(), 1);
    let arrangement = sent
        .first()
        .and_then(Call::arrangement)
        .ok_or("no arrangement")?;
    assert_eq!(arrangement.strip(2), expected);
    // The ride keeps its volume of 80, and the gain is the square of that.
    assert_eq!(
        arrangement.strip(0),
        StripSettings::new(0.8 * 0.8, EqSettings::FLAT)
    );
    // The arrangement made the separate strip command unnecessary.
    assert!(
        sent.iter()
            .all(|call| !matches!(call, Call::TrackStrip(..)))
    );
    assert!(!is_pending(&app));
    Ok(())
}

#[test]
fn a_warning_about_a_sound_that_was_refused_and_then_undone_does_not_stay()
-> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, output, _host) = with_sound();
    app.send_changes();
    output.borrow_mut().calls.clear();
    let chosen = app.model.rows.first().ok_or("no row")?.sound.clone();
    // A file that is not there, as a Redo brings it back: the arrangement
    // with its stand-in is built, and the audio thread has no room for it.
    let missing = directory.path().join("missing.wav");
    app.model.set_sound(0, SoundChoice::file(missing));
    output.borrow_mut().queue = Queue::Full(1);
    assert!(app.send_changes());
    assert!(sound_text(&app)?.contains("using a synthesised sound instead"));
    assert!(matches!(app.sounds, Sounds::StandIn(_)));

    // Undone before it was taken: the model is what the audio thread has.
    app.model.set_sound(0, chosen);
    assert!(!app.send_changes());
    assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
    assert!(app.shown().is_none());
    assert_eq!(app.sounds, Sounds::AsChosen);
    assert!(!is_pending(&app));
    Ok(())
}

#[test]
fn a_restored_pattern_is_given_to_the_audio_thread_whole() {
    let (mut app, output, _host) = with_sound();
    app.send_changes();
    output.borrow_mut().calls.clear();
    // The same pattern as the one that is playing: nothing differs.
    app.recovered = Some(app.model.clone());
    app.settle_offer(Offer::Restore);
    app.send_changes();
    assert!(matches!(
        calls(&output).as_slice(),
        [Call::OpenPattern(mix, bpm, master)]
            if *mix.pattern() == app.model.pattern()
                && *bpm == app.model.bpm.bpm()
                && *master == app.model.master.to_settings()
    ));
}

#[test]
fn a_track_that_is_gone_leaves_no_strip_to_send_and_a_refused_strip_is_retried()
-> Result<(), Box<dyn Error>> {
    let (mut app, output, _host) = with_sound();
    app.send_changes();
    output.borrow_mut().calls.clear();
    // A track that is gone has no strip to send: the arrangement without it is all.
    app.model.remove_row(3);
    app.send_changes();
    assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
    assert!(!is_pending(&app));
    output.borrow_mut().calls.clear();

    // A full queue keeps the strip pending for the next frame.
    app.model.rows.first_mut().ok_or("no row")?.strip.volume = Volume::clamped(10);
    output.borrow_mut().queue = Queue::Full(1);
    app.send_changes();
    assert!(is_pending(&app));
    app.send_changes();
    assert_eq!(calls(&output).len(), 1);
    assert!(!is_pending(&app));
    Ok(())
}

#[test]
fn a_full_queue_is_retried_on_the_next_frame() {
    let (mut app, output, _host) = with_sound();
    // The audio thread is behind for the first command.
    output.borrow_mut().queue = Queue::Full(1);
    app.send_changes();
    assert_eq!(calls(&output).len(), 0);
    assert!(!has_arrangement(&app));
    // Not an error the user needs to see.
    assert!(app.audio.error().is_none());
    app.send_changes();
    let sent = calls(&output);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(has_arrangement(&app));
}

#[test]
fn a_refused_tempo_or_equalizer_does_not_lose_the_arrangement() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    harness.state_mut().model.bpm = tempo(90);
    output.borrow_mut().queue = Queue::Full(1);
    harness.step();
    assert!(is_pending(harness.state()));
    harness.step();
    assert_eq!(calls(&output), vec![Call::Tempo(90)]);
    output.borrow_mut().calls.clear();

    harness.state_mut().model.master.set_eq(1, 1, 1);
    output.borrow_mut().queue = Queue::Full(1);
    harness.step();
    assert!(is_pending(harness.state()));
    harness.step();
    assert_eq!(
        calls(&output),
        vec![Call::Master(StripSettings::new(
            1.0,
            EqSettings::new(1.0, 1.0, 1.0)
        ))]
    );
}

#[test]
fn a_real_audio_error_is_shown_as_a_notice() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    output.borrow_mut().queue = Queue::Broken;
    harness.state_mut().audio.forget_arrangement();
    harness.step();
    harness.step();
    harness.get_by_label_contains("no audio output device available");
}

// ---- play, stop and the readout ---------------------------------------

#[test]
fn the_play_button_toggles_playback() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    harness.get_by_label("Play").click();
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);

    // The audio thread started: the button now stops.
    output.borrow_mut().transport = Transport::Playing;
    harness.step();
    harness.get_by_label("Stop").click();
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
}

#[test]
fn two_presses_on_the_same_displayed_command_only_send_it_once() -> Result<(), Box<dyn Error>> {
    for space in [false, true] {
        let (mut harness, menu, output, _host) = with_menu();
        for label in ["Play", "Stop"] {
            menu.send(MenuAction::TogglePlay)?;
            if space {
                harness.key_press(egui::Key::Space);
            } else {
                harness.get_by_label(label).click_accesskit();
            }
            harness.run_steps(3);
            if label == "Play" {
                assert_eq!(calls(&output), [Call::Play], "Space {space}");
            }
        }
        assert_eq!(calls(&output), [Call::Play, Call::Stop]);
    }
    Ok(())
}

#[test]
fn a_second_stop_cannot_restart_a_groove_as_the_retry_goes_through() -> Result<(), Box<dyn Error>> {
    for by_menu in [true, false] {
        let (mut harness, menu, output, _) = with_menu();
        menu.send(MenuAction::TogglePlay)?;
        harness.run_steps(2);
        output.borrow_mut().queue = Queue::Full(1);
        harness.get_by_label("Stop").click_accesskit();
        harness.step();
        harness.get_by_label("Stop");
        assert_eq!(calls(&output), [Call::Play]);
        if by_menu {
            menu.send(MenuAction::TogglePlay)?;
        } else {
            harness.key_press(egui::Key::Space);
        }
        harness.run_steps(3);
        assert_eq!(calls(&output), [Call::Play, Call::Stop]);
        harness.get_by_label("Play").click_accesskit();
        harness.run_steps(2);
        assert_eq!(calls(&output), [Call::Play, Call::Stop, Call::Play]);
    }
    Ok(())
}

#[test]
fn a_stop_by_space_or_menu_cannot_play_the_new_device() -> Result<(), Box<dyn Error>> {
    for started in [false, true] {
        for (by_menu, space) in [(false, true), (true, false), (true, true)] {
            let (mut harness, menu, output, host) = with_menu();
            harness.key_press(egui::Key::Space);
            harness.step();
            assert_eq!(calls(&output), [Call::Play]);
            if started {
                output.borrow_mut().transport = Transport::Playing;
            }
            harness.step();
            harness.get_by_label("Stop");
            let next = fake::output();
            host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
            if by_menu {
                menu.send(MenuAction::TogglePlay)?;
            }
            if space {
                harness.key_press(egui::Key::Space);
            }
            output.borrow_mut().failed = true;
            harness.run_steps(3);
            let sent = calls(&next);
            assert!(sent.iter().any(|call| call.arrangement().is_some()));
            assert!(
                !sent.contains(&Call::Play),
                "started {started}, menu {by_menu}, space {space}"
            );

            // A fresh press on the new output still starts it.
            harness.key_press(egui::Key::Space);
            harness.step();
            assert_eq!(calls(&next).iter().filter(|c| **c == Call::Play).count(), 1);
        }
    }
    Ok(())
}

#[test]
fn typing_cannot_carry_a_menu_stop_to_a_replacement_output() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, output, host) = with_menu();
    output.borrow_mut().transport = Transport::Playing;
    harness.get_by_label("Track 1 notation").click();
    harness.run();
    harness.get_by_label("Stop");
    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    harness.event(egui::Event::Text("x".into()));
    menu.send(MenuAction::TogglePlay)?;
    output.borrow_mut().failed = true;
    harness.run_steps(4);
    assert!(!calls(&next).contains(&Call::Play));
    Ok(())
}

#[test]
fn a_menu_choice_plays_and_stops_like_the_button() -> Result<(), Box<dyn Error>> {
    let (mut harness, menu, output, _host) = with_menu();
    menu.send(MenuAction::TogglePlay)?;
    harness.step();
    output.borrow_mut().transport = Transport::Playing;
    menu.send(MenuAction::TogglePlay)?;
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
    Ok(())
}

#[test]
fn space_toggles_playback_unless_typing() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    harness.key_press(egui::Key::Space);
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);

    // While a text field has the focus, Space is a space.
    harness.get_by_label("Track 1 notation").click();
    harness.step();
    harness.key_press(egui::Key::Space);
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);
}

/// The label of the Play button: "Stop" while the output says it plays.
fn play_button(harness: &Harness<'static, DrumApp>) -> Option<&'static str> {
    ["Play", "Stop"]
        .into_iter()
        .find(|label| harness.query_by_label(label).is_some())
}

/// A window whose output does what `transport` says, with the first frame done and the calls cleared.
fn transport_harness(
    transport: Transport,
) -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().transport = transport;
    harness.step();
    output.borrow_mut().calls.clear();
    (harness, output, host)
}

#[test]
fn a_second_space_stops_even_before_the_first_buffer() {
    let (mut harness, output, _) = transport_harness(Transport::Stopped);
    harness.key_press(egui::Key::Space);
    harness.step();
    harness.step();
    assert_eq!(play_button(&harness), Some("Stop"));
    assert!(harness.query_by_label_contains("Beat 1").is_none());
    harness.key_press(egui::Key::Space);
    harness.step();
    assert_eq!(calls(&output), [Call::Play, Call::Stop]);
    harness.step();
    assert_eq!(play_button(&harness), Some("Play"));
}

#[test]
fn the_button_can_cancel_a_refused_play_before_the_retry() {
    let (mut harness, output, _) = transport_harness(Transport::Stopped);
    output.borrow_mut().queue = Queue::Full(2);
    harness.key_press(egui::Key::Space);
    harness.step();
    harness.step();
    assert_eq!(play_button(&harness), Some("Stop"));
    harness.get_by_label("Stop").click_accesskit();
    harness.step();
    harness.step();
    assert_eq!(calls(&output), [Call::Stop]);
    assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
}

#[test]
fn a_refused_stop_still_cancels_the_play_waiting_for_its_first_buffer() {
    let (mut harness, output, _) = transport_harness(Transport::Stopped);
    harness.key_press(egui::Key::Space);
    harness.step();
    output.borrow_mut().queue = Queue::Full(1);
    harness.key_press(egui::Key::Space);
    harness.step();
    harness.step();
    assert_eq!(calls(&output), [Call::Play, Call::Stop]);
}

#[test]
fn a_stop_dropped_by_a_full_queue_is_delivered_on_the_next_frame() {
    let (mut harness, output, _host) = transport_harness(Transport::Playing);
    output.borrow_mut().queue = Queue::Full(1);
    harness.get_by_label("Stop").click();
    harness.step();
    // Dropped: nothing arrived, and nothing is said about it.
    assert_eq!(calls(&output).len(), 0);
    assert!(harness.state().audio.error().is_none());
    // The button still tells the truth: the audio is playing.
    assert_eq!(play_button(&harness), Some("Stop"));
    // The next frame sends it again.
    harness.step();
    assert_eq!(calls(&output), vec![Call::Stop]);
    assert_eq!(
        play_button(&harness),
        Some("Stop"),
        "until the audio has stopped"
    );
    // Once the audio has stopped there is nothing left to send.
    output.borrow_mut().transport = Transport::Stopped;
    harness.step();
    harness.step();
    assert_eq!(calls(&output), vec![Call::Stop]);
    assert_eq!(play_button(&harness), Some("Play"));
    assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
}

#[test]
fn a_play_dropped_by_a_full_queue_is_delivered_on_the_next_frame() {
    let (mut harness, output, _host) = transport_harness(Transport::Stopped);
    output.borrow_mut().queue = Queue::Full(1);
    harness.get_by_label("Play").click();
    harness.step();
    assert_eq!(calls(&output).len(), 0);
    assert_eq!(play_button(&harness), Some("Play"));
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);
    // Delivered once: it is not sent again while the audio thread picks it up.
    output.borrow_mut().transport = Transport::Playing;
    harness.step();
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);
    assert_eq!(play_button(&harness), Some("Stop"));
}

#[test]
fn a_command_that_keeps_being_dropped_is_sent_again_only_every_fifty_milliseconds() {
    let (mut harness, output, host) = transport_harness(Transport::Playing);
    output.borrow_mut().queue = Queue::Full(3);
    harness.get_by_label("Stop").click();
    harness.step();
    // The first retry is on the next frame, and is refused.
    harness.step();
    assert_eq!(output.borrow().queue, Queue::Full(1));
    // More frames in no time at all do not try again.
    harness.step();
    harness.step();
    assert_eq!(output.borrow().queue, Queue::Full(1));
    // Fifty milliseconds later it does, is refused for the last time, and waits again.
    host.borrow_mut().clock += RETRY_INTERVAL;
    harness.step();
    assert_eq!(output.borrow().queue, Queue::Open);
    assert_eq!(calls(&output), Vec::<Call>::new());
    harness.step();
    assert_eq!(calls(&output), Vec::<Call>::new(), "not yet");
    host.borrow_mut().clock += RETRY_INTERVAL;
    harness.step();
    assert_eq!(calls(&output), vec![Call::Stop]);
}

#[test]
fn a_waiting_command_asks_for_a_frame_without_busy_looping() {
    let app = quiet();
    let waiting = |wait| Activity {
        retrying: Some(wait),
        ..activity(Transport::Stopped, None)
    };
    // Due at once: the next frame, which is no sooner than a frame.
    assert_eq!(
        app.repaint_wait(waiting(Duration::ZERO)),
        Some(FRAME_INTERVAL)
    );
    // Due later: then.
    assert_eq!(
        app.repaint_wait(waiting(RETRY_INTERVAL)),
        Some(RETRY_INTERVAL)
    );
    // While playing too, when nothing is drawn for longer than that.
    let playing = |retrying| Activity {
        retrying,
        ..activity(Transport::Playing, None)
    };
    assert_eq!(app.repaint_wait(playing(None)), Some(MAX_WAIT));
    assert_eq!(
        app.repaint_wait(playing(Some(RETRY_INTERVAL))),
        Some(RETRY_INTERVAL)
    );
    assert_eq!(
        app.repaint_wait(playing(Some(Duration::ZERO))),
        Some(FRAME_INTERVAL)
    );
}

#[test]
fn a_dropped_command_is_forgotten_when_the_output_is_lost() {
    let (mut harness, output, _host) = transport_harness(Transport::Playing);
    output.borrow_mut().queue = Queue::Full(5);
    harness.get_by_label("Stop").click();
    harness.step();
    assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
    output.borrow_mut().failed = true;
    harness.step();
    assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
    assert_eq!(calls(&output).len(), 0);
}

#[test]
fn a_command_without_an_output_waits_for_nothing() {
    let mut app = silent();
    app.audio.hold(Command::Play, Instant::now());
    retry_any(&mut app, Instant::now());
    assert!(app.audio.retry_wait(Instant::now()).is_none());
    // Nor does a press with no output start one.
    app.audio
        .send_transport(Command::Play, false, Instant::now());
    assert!(app.audio.retry_wait(Instant::now()).is_none());
}

#[test]
fn play_after_autoplay_flag() {
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let app = DrumApp::new(Box::new(FakeHost(host))).with_autoplay(true);
    // A new window has sent nothing yet: all of it goes before Play.
    let sent = calls(&output);
    assert!(
        matches!(
            sent.as_slice(),
            [
                Call::Arrangement(_),
                Call::Tempo(_),
                Call::Master(_),
                Call::Play
            ]
        ),
        "{sent:?}"
    );

    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let _ = DrumApp::new(Box::new(FakeHost(host))).with_autoplay(false);
    assert_eq!(calls(&output).len(), 0);

    // Without sound there is nothing to start, and nothing goes wrong.
    let _ = silent().with_autoplay(true);
    drop(app);
}

#[test]
fn while_playing_the_window_shows_the_beat() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = 5.3;
    }
    harness.step();
    harness.get_by_label("Stop");
    harness.get_by_label_contains("Beat 6");
    // Stopped again: the readout goes away.
    output.borrow_mut().transport = Transport::Stopped;
    harness.step();
    harness.get_by_label("Play");
    assert!(harness.query_by_label_contains("Beat 6").is_none());
}

#[test]
fn the_beat_shown_is_the_one_heard_one_latency_ago() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = 5.3;
    }
    harness.step();
    harness.get_by_label_contains("Beat 6");
    // One second at 100 bpm is 1.67 beats: what is heard is at beat 3.63.
    output.borrow_mut().latency = Some(Duration::from_secs(1));
    harness.step();
    harness.get_by_label_contains("Beat 4");
    assert!(harness.query_by_label_contains("Beat 6").is_none());
    // More latency than playing time: still at the start, never negative.
    output.borrow_mut().latency = Some(Duration::from_secs(60));
    harness.step();
    harness.get_by_label_contains("Beat 1");
}

#[test]
fn the_output_latency_is_shown_once_known() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    assert!(harness.query_by_label_contains("Output latency").is_none());
    output.borrow_mut().latency = Some(Duration::from_micros(5_300));
    harness.step();
    harness.get_by_label("Output latency 5.3 ms");
    // A lost output no longer says anything about the latency.
    output.borrow_mut().failed = true;
    harness.step();
    assert!(harness.query_by_label_contains("Output latency").is_none());
}

#[test]
fn the_latency_label_explains_the_connected_output_on_hover_and_to_a_screen_reader() {
    let (app, output, _) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    let before = "Sample rate 44100 Hz\nBuffer unknown\nOverruns since opening this output: 0\nAn overrun can cause a click or gap.";
    assert_eq!(
        harness
            .get_by_label("Audio output")
            .accesskit_node()
            .description()
            .as_deref(),
        Some(before)
    );
    {
        let mut state = output.borrow_mut();
        state.sample_rate = 48_000;
        state.buffer = Some(Duration::from_micros(5333));
        state.latency = Some(Duration::from_micros(7600));
        state.overruns = 3;
    }
    harness.run_steps(2);
    let latency = harness.get_by_label("Output latency 7.6 ms");
    let help = "Sample rate 48000 Hz\nBuffer 5.3 ms\nOverruns since opening this output: 3\nAn overrun can cause a click or gap.";
    assert_eq!(
        latency.accesskit_node().description().as_deref(),
        Some(help)
    );
    latency.hover();
    harness.run_steps(8);
    harness.get_by_label(help);
    output.borrow_mut().failed = true;
    harness.run_steps(2);
    assert!(harness.query_by_label(help).is_none());
    assert!(harness.query_by_label("Audio output").is_none());
}

// ---- losing the sound device ------------------------------------------

/// Plays on a fake output that then goes away, with `spare` outputs queued to replace it.
fn lost_device(
    spares: Vec<Result<SharedOutput, String>>,
) -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
    let output = fake::output();
    let host = fake::host([Ok(Rc::clone(&output))]);
    let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
    let mut harness = harness_for(app);
    harness.step();
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.failed = true;
    }
    host.borrow_mut().outputs.extend(spares);
    (harness, output, host)
}

#[test]
fn a_lost_device_shows_a_warning_and_stops_pretending_to_play() {
    let (mut harness, output, host) = lost_device(vec![]);
    // Only logic runs while hidden. A lost stream must be released even
    // then, without opening another one until the window returns.
    let _ = harness
        .ctx
        .clone()
        .run_logic(&egui::RawInput::default(), |ctx| {
            eframe::App::logic(harness.state_mut(), ctx, &mut eframe::Frame::_new_kittest());
        });
    assert_eq!(Rc::strong_count(&output), 1);
    assert_eq!(host.borrow().open_attempts.len(), 1);
    harness.step();
    harness.get_by_label_contains("Audio device was lost");
    // The dead output still says it is playing; the window does not believe it.
    harness.get_by_label("Play");
    assert!(harness.query_by_label_contains("Beat").is_none());

    // Neither Play nor edits are sent into the dead output.
    let before = calls(&output).len();
    harness.get_by_label("Play").click();
    harness.step();
    harness.state_mut().model.bpm = tempo(150);
    harness.step();
    assert_eq!(calls(&output).len(), before);
}

#[test]
fn a_lost_device_is_replaced_and_gets_everything_again() {
    let fresh = fake::output();
    let (mut harness, _old, host) = lost_device(vec![Ok(Rc::clone(&fresh))]);
    let initial = harness.state().model.bpm.bpm();
    let changed = if initial == 133 { 100 } else { 133 };
    harness.state_mut().model.bpm = tempo(changed);
    harness.step();
    assert_eq!(host.borrow().open_attempts, [initial, changed]);
    // The warning is gone and the new output has the pattern, tempo and equalizer.
    harness.step();
    assert!(
        harness
            .query_by_label_contains("Audio device was lost")
            .is_none()
    );
    let sent = calls(&fresh);
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert!(matches!(sent.first(), Some(Call::Arrangement(_))));
    assert_eq!(sent.get(1), Some(&Call::Tempo(changed)));
    assert!(matches!(sent.get(2), Some(Call::Master(_))));
    assert!(harness.state().audio.error().is_none());
    // It starts stopped.
    harness.get_by_label("Play");
}

#[test]
fn reconnecting_is_tried_at_most_once_a_second() {
    let (mut harness, _old, host) = lost_device(vec![]);
    // The device does not come back: the first frame tries once, the next ones wait.
    for _ in 0..5 {
        harness.step();
    }
    assert_eq!(host.borrow().open_attempts.len(), 2);
    fake::advance(&host, Duration::from_millis(900));
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 2);
    fake::advance(&host, Duration::from_millis(100));
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 3);
    // The warning stays while there is no device.
    harness.get_by_label_contains("Audio device was lost");

    // When the device returns, the next attempt takes it.
    let fresh = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&fresh)));
    fake::advance(&host, Duration::from_secs(1));
    harness.step();
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 4);
    assert!(
        harness
            .query_by_label_contains("Audio device was lost")
            .is_none()
    );
    assert_eq!(calls(&fresh).len(), 3);
}

#[test]
fn a_held_space_bar_toggles_only_once() {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    output.borrow_mut().calls.clear();

    // Down and held: the second press without a release is a repeat.
    harness.key_down(egui::Key::Space);
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);
    output.borrow_mut().transport = Transport::Playing;
    harness.key_down(egui::Key::Space);
    harness.step();
    assert_eq!(calls(&output), vec![Call::Play]);
}

/// That the first track was muted, and that the audio output heard of it before Play.
fn assert_muted_before_play(
    harness: &Harness<'_, DrumApp>,
    output: &SharedOutput,
) -> Result<(), Box<dyn Error>> {
    let sent = calls(output);
    let muted = sent
        .iter()
        .position(|call| matches!(call, Call::TrackStrip(0, _)))
        .ok_or("the mute was not sent")?;
    let played = sent
        .iter()
        .position(|call| *call == Call::Play)
        .ok_or("Play was not sent")?;
    assert!(muted < played, "{sent:?}");
    let rows = &harness.state().model.rows;
    assert!(rows.first().is_some_and(|row| row.muted));
    Ok(())
}

#[test]
fn a_track_muted_in_the_frame_of_play_is_muted_before_play() -> Result<(), Box<dyn Error>> {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    harness.step();
    output.borrow_mut().calls.clear();

    // The harness gives every queued event a frame of its own, so these
    // are put into the frames by hand: the button is pressed in one, and
    // let go in the next, the one in which the space bar is pressed too.
    let pos = harness.get_by_label("Track 1 mute").rect().center();
    let events = &mut harness.input_mut().events;
    events.extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
    harness.step();
    assert_eq!(calls(&output), Vec::new());
    let events = &mut harness.input_mut().events;
    events.extend([mouse_button(pos, false), space_bar()]);
    harness.step();
    assert_muted_before_play(&harness, &output)
}

#[test]
fn a_track_muted_in_the_frame_that_tries_play_again_is_muted_before_play()
-> Result<(), Box<dyn Error>> {
    let (app, output, _host) = with_sound();
    let mut harness = harness_for(app);
    harness.step();
    harness.step();
    output.borrow_mut().calls.clear();

    // The space bar while the Mute button is held down: the audio thread
    // does not take Play, so it waits for the next frame.
    let pos = harness.get_by_label("Track 1 mute").rect().center();
    output.borrow_mut().queue = Queue::Full(1);
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(pos),
        mouse_button(pos, true),
        space_bar(),
    ]);
    harness.step();
    assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
    assert_eq!(calls(&output), Vec::new());

    // The button is let go in the frame that tries Play again.
    harness.input_mut().events.push(mouse_button(pos, false));
    harness.step();
    assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
    assert_muted_before_play(&harness, &output)
}

#[test]
fn a_sound_file_restored_after_failing_is_used_at_every_rate() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let (mut app, host) = quiet_with_host();
    app.set_custom_sound(0, directory.path().join("hit.wav"));
    assert_eq!(
        app.resolve_arrangement(&Snapshot::of(&app.model), 44_100)
            .1
            .len(),
        1
    );
    write_wav(directory.path(), "hit.wav")?;
    let exported = directory.path().join("loop.wav");
    export(&mut app, &host, Export::Wav, &exported);
    assert!(exported.exists());
    for rate in [44_100, EXPORT_SAMPLE_RATE] {
        let (arrangement, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), rate);
        assert_eq!(problems, Vec::new());
        assert_ne!(arrangement.sound(0).ok_or("no sound")?, &ride(rate));
    }
    Ok(())
}

// ---- no sound output at launch ------------------------------------------

#[test]
fn an_output_that_could_not_be_opened_at_launch_is_tried_again_once_a_second() {
    let (app, host) = silent_with_host();
    let mut harness = harness_for(app);
    harness.run();
    assert_eq!(host.borrow().open_attempts.len(), 1);
    harness.get_by_label_contains("no audio output device available");

    fake::advance(&host, Duration::from_millis(900));
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 1);
    fake::advance(&host, Duration::from_millis(100));
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 2);

    // The device is plugged in: the next try takes it, and gives it everything.
    let output = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&output)));
    fake::advance(&host, Duration::from_secs(1));
    harness.step();
    harness.step();
    assert!(harness.state().audio.has_output());
    assert!(harness.state().audio.error().is_none());
    assert!(harness.query_by_label_contains("No sound").is_none());
    assert_eq!(calls(&output).len(), 3);
    // Working audio is not looked for again.
    fake::advance(&host, Duration::from_secs(5));
    harness.step();
    assert_eq!(host.borrow().open_attempts.len(), 3);
}

// ---- what the playhead follows -------------------------------------------

#[test]
fn every_track_is_heard_at_its_own_published_position() -> Result<(), Box<dyn Error>> {
    let (mut app, output, _host) = with_sound();
    app.model.set_own_bpm(2, Some(tempo(200)));
    {
        let mut state = output.borrow_mut();
        state.position = 4.0;
        // The third track runs on its own clock; the others have no entry of their own.
        state.cells = app.model.rows.iter().map(fake::cell).collect();
        state.track_tempos = vec![tempo(100), tempo(100), tempo(200)];
        state.steps = vec![syzygy_engine::StepDuration::SIXTEENTH; 3];
        state.track_positions = vec![4.0, 4.0, 6.5];
        *state.steps.get_mut(2).ok_or("timing")? = syzygy_engine::StepDuration::SIXTEENTH.swung(
            syzygy_engine::Swing::Sixteenth(syzygy_engine::SwingAmount::TRIPLET),
        );
        state.latency = Some(Duration::from_millis(300));
    }
    let heard = app.heard_position().ok_or("no output")?;
    // 0.3 s is half a beat at 100 bpm (master) and a beat at 200 bpm (own).
    assert!((heard.beats - 3.5).abs() < 1e-9);
    assert!((heard.of_track(1) - 3.5).abs() < 1e-9);
    assert!((heard.of_track(2) - 5.5).abs() < 1e-9);
    assert_eq!(
        heard
            .timing
            .get(2)
            .copied()
            .flatten()
            .ok_or("track")?
            .step
            .swing(),
        syzygy_engine::Swing::Sixteenth(syzygy_engine::SwingAmount::TRIPLET)
    );
    Ok(())
}

#[test]
fn a_refused_export_leaves_the_sound_that_is_playing() -> Result<(), Box<dyn Error>> {
    let directory = tempfile::tempdir()?;
    let sound = write_wav(directory.path(), "hit.wav")?;
    let (mut app, output, host) = with_sound();
    app.set_custom_sound(0, sound.clone());
    app.send_changes();
    std::fs::remove_file(&sound)?;
    output.borrow_mut().calls.clear();
    let exported = directory.path().join("loop.wav");
    export(&mut app, &host, Export::Wav, &exported);
    assert!(!exported.exists());
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    app.send_changes();
    assert_eq!(calls(&output), vec![]);

    // The next export finds it when it is back.
    write_wav(directory.path(), "hit.wav")?;
    export(&mut app, &host, Export::Wav, &exported);
    assert!(exported.exists());
    Ok(())
}

#[test]
fn holding_a_key_on_the_play_button_starts_once_and_still_allows_stop() {
    for key in [egui::Key::Space, egui::Key::Enter] {
        let (app, output, _) = with_sound();
        let mut harness = harness_for(app);
        harness.get_by_label("Play").focus();
        harness.run();
        output.borrow_mut().calls.clear();
        harness.key_down(key);
        harness.step();
        output.borrow_mut().transport = Transport::Playing;
        harness.run_steps(3);
        assert!(harness.get_by_label("Stop").accesskit_node().is_focused());
        harness.key_down(key);
        harness.step();
        assert_eq!(calls(&output), [Call::Play]);
        harness.key_up(key);
        harness.step();
        harness.key_press(key);
        harness.run_steps(3);
        assert_eq!(calls(&output), [Call::Play, Call::Stop]);
    }
}

#[test]
fn a_new_track_cannot_inherit_swing_from_a_removed_track() -> Result<(), Box<dyn Error>> {
    let (mut app, output, _host) = with_sound();
    let first = app.model.rows.first().ok_or("row")?;
    let original = first.id;
    let mut state = output.borrow_mut();
    state.cells = vec![fake::cell(first)];
    state.position = 0.6;
    state.track_positions = vec![0.9];
    state.steps = vec![
        syzygy_engine::StepDuration::EIGHTH.swung(syzygy_engine::Swing::Eighth(
            syzygy_engine::SwingAmount::TRIPLET,
        )),
    ];
    drop(state);
    assert_eq!(app.heard_position().ok_or("old")?.of_track(0), 0.9);
    app.model.remove_row(0);
    let new = app.model.add_row().ok_or("new row")?;
    app.model.move_row(new, 0);
    let replacement = app.model.rows.first().ok_or("replacement")?.id;
    assert_ne!(replacement, original);
    let heard = app.heard_position().ok_or("output")?;
    assert_eq!(heard.timing.first(), Some(&None));
    assert_eq!(heard.of_track(0), 0.6);
    Ok(())
}

#[test]
fn swing_uses_the_published_tempo_until_the_callback_takes_an_edit() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let (mut app, output, _host) = with_sound();
    app.model.bpm = tempo(60);
    let row = app.model.rows.first_mut().ok_or("row")?;
    row.step = syzygy_document::model::StepChoice::Eighth;
    let mut state = output.borrow_mut();
    state.cells = vec![fake::cell(row)];
    state.position = 1.10;
    state.latency = Some(Duration::from_millis(300));
    state.steps = vec![
        syzygy_engine::StepDuration::EIGHTH
            .swung(Swing::Eighth(SwingAmount::new(75).ok_or("swing")?)),
    ];
    state.queue = Queue::Full(100);
    drop(state);
    let heard = app.heard_position().ok_or("output")?;
    let row = app.model.rows.first().ok_or("track")?;
    assert!((heard.beats - 0.60).abs() < 1e-9);
    assert_eq!(heard.playhead_step(0, row), 0);
    Ok(())
}

#[test]
fn swing_wakes_at_the_published_rate_until_the_first_new_buffer() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    for independent in [false, true] {
        let (mut app, output, _host) = with_sound();
        app.model.rows.truncate(1);
        let row = app.model.rows.first_mut().ok_or("track")?;
        row.step = syzygy_document::model::StepChoice::Eighth;
        row.own_bpm = independent.then_some(tempo(400));
        app.model.bpm = if independent { tempo(20) } else { tempo(400) };
        let mut state = output.borrow_mut();
        state.cells = vec![fake::cell(row)];
        state.position = 0.6;
        state.tempo = app.model.bpm;
        state.track_tempos = vec![tempo(400)];
        state.steps = vec![
            syzygy_engine::StepDuration::EIGHTH
                .swung(Swing::Eighth(SwingAmount::new(75).ok_or("amount")?)),
        ];
        state.transport = Transport::Playing;
        drop(state);
        assert!(!app.send_changes());
        if independent {
            app.model.set_own_bpm(0, Some(tempo(20)));
        } else {
            app.model.bpm = tempo(20);
        }
        let wait = |app: &DrumApp| {
            app.repaint_wait(activity(Transport::Playing, app.heard_position().as_ref()))
        };
        output.borrow_mut().queue = Queue::Full(1);
        assert!(app.send_changes());
        // From .60 to .75 beats at 400 BPM, even while the edit waits.
        assert_eq!(wait(&app), Some(Duration::from_micros(22_500)));
        output.borrow_mut().queue = Queue::Open;
        assert!(!app.send_changes());
        assert_eq!(wait(&app), Some(Duration::from_micros(22_500)));
        output.borrow_mut().track_tempos = vec![tempo(20)];
        output.borrow_mut().tempo = tempo(20);
        assert_eq!(wait(&app), Some(MAX_WAIT));
    }
    Ok(())
}

#[test]
fn a_delayed_playhead_uses_the_published_tuplet_during_an_edit() -> Result<(), Box<dyn Error>> {
    use syzygy_document::model::seconds_until_visible_change;
    use syzygy_engine::StepDuration;

    let model = syzygy_document::fixtures::sixteenths(&[(Instrument::Kick, "X......")]);
    let kick = model.rows.first().ok_or("track")?;
    let (app, output, _) = super::test_support::with_sound_for(model.clone());
    {
        let mut state = output.borrow_mut();
        // 19,341 frames minus 441 frames of delay is 5/7 of a beat.
        state.tempo = tempo(100);
        state.position = 19_341.0 / 26_460.0;
        state.cells = vec![fake::cell(kick)];
        state.track_tempos = vec![tempo(100)];
        state.track_positions = vec![state.position];
        state.steps = vec![StepDuration::tuplet(7, 1)?];
        state.latency = Some(Duration::from_millis(10));
    }
    let heard = app.heard_position().ok_or("position")?;
    assert_eq!(heard.playhead_step(0, kick), 5);
    let wait = seconds_until_visible_change(&heard, &model.rows, model.bpm).ok_or("redraw")?;
    assert!((wait - 0.6 / 7.0).abs() < 1e-9, "{wait}");
    Ok(())
}

fn switch_output(
    app: &mut DrumApp,
    old: &SharedOutput,
    host: &SharedHost,
    rate: u32,
) -> SharedOutput {
    old.borrow_mut().failed = true;
    let output = fake::output();
    output.borrow_mut().sample_rate = rate;
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&output)));
    fake::advance(host, crate::audio_link::RECONNECT_INTERVAL);
    assert!(app.update_output(Some(app.host.now())));
    assert!(!app.send_changes());
    output
}

#[test]
fn replacing_outputs_releases_only_obsolete_sample_rates() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let file = write_wav(dir.path(), "kick.wav")?;
    let (mut app, mut output, host) = with_sound();
    output.borrow_mut().sample_rate = 44_100;
    app.set_custom_sound(0, file.clone());
    assert!(!app.send_changes());
    assert_eq!(app.library.cached_files(), 1);
    for (rate, expected) in [
        (96_000, 1),
        (EXPORT_SAMPLE_RATE, 1),
        (192_000, 2),
        (192_000, 2),
    ] {
        let reads = app.library.reads();
        let same_rate = output.borrow().sample_rate == rate;
        if same_rate {
            std::fs::remove_file(&file)?;
        }
        output = switch_output(&mut app, &output, &host, rate);
        assert_eq!(app.library.cached_files(), expected, "at {rate} Hz");
        assert_eq!(app.library.reads(), reads + usize::from(!same_rate));
        assert!(matches!(app.sounds, Sounds::AsChosen));
    }
    Ok(())
}

#[test]
fn a_wav_kept_for_a_missing_file_is_released_after_reload() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let file = write_wav(dir.path(), "kick.wav")?;
    let (mut app, mut output, host) = with_sound();
    output.borrow_mut().sample_rate = 44_100;
    app.model.rows.truncate(1);
    app.set_custom_sound(0, file.clone());
    assert!(!app.send_changes());
    std::fs::remove_file(&file)?;
    output = switch_output(&mut app, &output, &host, 96_000);
    assert!(matches!(app.sounds, Sounds::StandIn(_)));
    let reads = app.library.reads();
    output = switch_output(&mut app, &output, &host, 44_100);
    assert_eq!(app.library.reads(), reads);
    assert!(matches!(app.sounds, Sounds::AsChosen));

    for rate in [96_000, 192_000] {
        output = switch_output(&mut app, &output, &host, rate);
        assert!(matches!(app.sounds, Sounds::StandIn(_)));
        assert_eq!(app.library.cached_files(), 1);
        replace_wav(&file)?;
        app.press_transport(Some(Command::Play));
        assert!(matches!(app.sounds, Sounds::AsChosen));
        assert_eq!(app.library.cached_files(), 1);
        std::fs::remove_file(&file)?;
    }
    Ok(())
}

#[test]
fn returning_to_a_device_keeps_a_sample_after_export_or_changing_sound()
-> Result<(), Box<dyn Error>> {
    use std::sync::Arc;
    use syzygy_document::fixtures::{row_mut, shaker};
    for exported in [true, false] {
        let dir = tempfile::tempdir()?;
        let file = write_wav(dir.path(), "sample.wav")?;
        let expected = fresh_sound(&file, 44_100)?;
        let (mut app, mut output, host) = with_sound();
        app.model.rows.truncate(1);
        output.borrow_mut().sample_rate = 44_100;
        row_mut(&mut app.model, 0)?.set_instrument(Arc::new(shaker()?));
        app.set_custom_sound(0, file.clone());
        assert!(!app.send_changes());
        let chosen = row_mut(&mut app.model, 0)?.sound.clone();
        let other_rate = if exported {
            let path = dir.path().join("loop.wav");
            export(&mut app, &host, Export::Wav, &path);
            assert!(path.is_file());
            assert_eq!(app.library.cached_files(), 2);
            EXPORT_SAMPLE_RATE
        } else {
            app.model.set_sound(0, SoundChoice::builtin(0));
            assert!(!app.send_changes());
            96_000
        };
        let reads = app.library.reads();
        std::fs::remove_file(file)?;
        for rate in [other_rate, 44_100] {
            output = switch_output(&mut app, &output, &host, rate);
            assert!(matches!(app.sounds, Sounds::AsChosen), "at {rate} Hz");
        }
        app.model.set_sound(0, chosen);
        assert!(!app.send_changes());
        assert!(matches!(app.sounds, Sounds::AsChosen));
        let sent = calls(&output);
        let last = sent.iter().rev().find_map(|call| match call {
            Call::Arrangement(mix) => mix.sound(0),
            _ => None,
        });
        assert_eq!(last, Some(&expected));
        assert_eq!(app.library.reads(), reads);
    }
    Ok(())
}

#[test]
fn play_and_retry_try_one_arrangement_per_frame() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let (mut h, menu, output, host) = with_menu();
    h.run();
    h.state_mut()
        .set_custom_sound(0, dir.path().join("ride.wav"));
    output.borrow_mut().calls.clear();
    let reads = h.state().library.reads();
    output.borrow_mut().queue = Queue::Full(2);
    menu.send(MenuAction::TogglePlay)?;
    h.step();
    assert_eq!(output.borrow().queue, Queue::Full(1));
    assert_eq!(h.state().library.reads(), reads + 1);
    assert_eq!(calls(&output), []);
    h.state_mut().model.set_notation(0, "Xx...");
    fake::advance(&host, RETRY_INTERVAL);
    h.step();
    assert_eq!(output.borrow().queue, Queue::Open);
    assert_eq!(h.state().library.reads(), reads + 1);
    assert_eq!(calls(&output), []);
    write_wav(dir.path(), "ride.wav")?;
    let early = std::time::Duration::from_millis(1);
    fake::advance(
        &host,
        RETRY_INTERVAL.checked_sub(early).ok_or("retry interval")?,
    );
    h.step();
    assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
    fake::advance(&host, early);
    h.step();
    let sent = calls(&output);
    let [Call::Arrangement(mix), Call::Play] = sent.as_slice() else {
        return Err("expected the current arrangement then a single Play".into());
    };
    assert_eq!(mix.pattern(), &h.state().model.pattern());
    assert!(matches!(h.state().sounds, Sounds::AsChosen));
    assert_eq!(h.state().library.reads(), reads + 2);
    h.step();
    assert_eq!(calls(&output), sent);
    Ok(())
}

#[test]
fn a_partial_send_can_finish_before_retrying_play() -> Result<(), Box<dyn Error>> {
    let (mut h, menu, output, host) = with_menu();
    h.run();
    h.state_mut().model.set_notation(0, "Xx...");
    slow_down(h.state_mut());
    output.borrow_mut().calls.clear();
    output.borrow_mut().queue = Queue::FullAfter(1);
    menu.send(MenuAction::TogglePlay)?;
    h.step();
    assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
    fake::advance(&host, RETRY_INTERVAL);
    h.step();
    assert!(matches!(
        calls(&output).as_slice(),
        [Call::Arrangement(_), Call::Tempo(73), Call::Play]
    ));
    Ok(())
}
