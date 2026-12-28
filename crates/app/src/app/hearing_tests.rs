//! When a track is heard once: after a change of how it sounds while the
//! groove is stopped, and when the user asks for it.

use std::error::Error;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::Transport;
use syzygy_document::instrument::kit::Kit;
use syzygy_document::model::{Model, SoundChoice};
use syzygy_engine::{Instrument, Step};

use super::DrumApp;
use super::test_support::{calls, silent_with_host, with_sound_for};
use super::ui_tests::{repaint_delay, window};
use crate::audio_link::RETRY_INTERVAL;
use crate::fake::{self, Call, Queue, SharedHost, SharedOutput, advance};
use crate::menu::MenuAction;
use syzygy_document::fixtures::{four_tracks, row_mut, shaker, shared_ride};

type TestResult = Result<(), Box<dyn Error>>;

/// A window with a sound output that has been given the whole pattern.
struct Rig {
    harness: Harness<'static, DrumApp>,
    output: SharedOutput,
    host: SharedHost,
}

impl Rig {
    fn new(model: Model) -> Self {
        let (app, output, host) = with_sound_for(model);
        let mut harness = window(app, 1100.0, egui::Theme::Dark);
        harness.set_size(egui::vec2(1100.0, 1200.0));
        harness.run();
        output.borrow_mut().calls.clear();
        Self {
            harness,
            output,
            host,
        }
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run();
    }

    /// Moves the slider called `label` to `value`, as a screen reader does.
    fn set(&mut self, label: &str, value: f64) {
        let slider = self.harness.get_by(|node| {
            node.role() == egui::Role::Slider && node.label().as_deref() == Some(label)
        });
        slider.set_value_accesskit(value);
        self.harness.run();
    }

    /// The strokes that were asked for since the last look, by their tracks.
    fn heard(&mut self) -> Vec<usize> {
        let tracks = calls(&self.output)
            .iter()
            .filter_map(|call| match call {
                Call::Strike(track, Step::Accent) => Some(*track),
                _ => None,
            })
            .collect();
        self.output.borrow_mut().calls.clear();
        tracks
    }

    /// A replacement gets the latest arrangement and starts silent.
    fn replace_output(&mut self) {
        let next = fake::output();
        self.host
            .borrow_mut()
            .outputs
            .push_back(Ok(Rc::clone(&next)));
        self.output.borrow_mut().failed = true;
        self.harness.run_steps(3);
        let sent = calls(&next);
        assert!(sent.iter().any(|call| call.arrangement().is_some()));
        assert!(
            !sent
                .iter()
                .any(|call| matches!(call, Call::Play | Call::Strike(..) | Call::Click))
        );
        self.output = next;
    }

    fn open_panel(&mut self, track: usize) {
        self.click(&format!("Track {track} edit the instrument"));
    }
}

/// The first and the third track play one shaker, with a second sound that is a tom.
fn shared_shaker() -> Result<Model, Box<dyn Error>> {
    let mut made = shaker()?;
    made.sounds.add_like(0);
    made.sounds.get_mut(1).design = Kit::shipped().start(Instrument::Tom);
    let made = Arc::new(made);
    let mut model = four_tracks();
    for index in [0, 2] {
        row_mut(&mut model, index)?.set_instrument(Arc::clone(&made));
    }
    Ok(model)
}

#[test]
fn what_is_picked_for_a_stopped_track_is_heard_once() {
    let mut rig = Rig::new(four_tracks());
    rig.click("Track 1 sound");
    rig.click("Ride · Bow · Dark");
    assert_eq!(rig.heard(), [0]);
    rig.click("Track 2 instrument");
    rig.click("Cowbell");
    assert_eq!(rig.heard(), [1]);
    rig.click("Track 3 instrument");
    rig.click("Make my own Snare…");
    // It starts out with the sound that the track plays already.
    assert_eq!(rig.heard(), Vec::<usize>::new());
    rig.click("New instrument");
    rig.click("Tom presets");
    rig.click("Tom · Mid · Centre");
    assert_eq!(rig.heard(), [4]);
}

#[test]
fn what_is_changed_in_the_panel_is_heard_on_that_track_only() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(3);
    assert_eq!(rig.heard(), Vec::<usize>::new());
    // Both tracks of the instrument change, and the one that was touched is heard.
    rig.set("Track 3 stick", 0.9);
    assert_eq!(rig.heard(), [2]);
    rig.click("Track 3 load preset");
    rig.click("Cowbell presets");
    rig.click("Cowbell · High");
    assert_eq!(rig.heard(), [2]);
    rig.click("Track 3 sound Dry 2");
    assert_eq!(rig.heard(), [2]);
    rig.click("Track 3 remove the sound");
    assert_eq!(rig.heard(), [2]);
    Ok(())
}

#[test]
fn the_knobs_that_take_over_from_a_file_are_heard() -> TestResult {
    let mut made = shaker()?;
    made.sounds.get_mut(0).file = Some("/nowhere/clap.wav".into());
    let mut model = four_tracks();
    row_mut(&mut model, 1)?.set_instrument(Arc::new(made));
    let mut rig = Rig::new(model);
    rig.open_panel(2);
    rig.click("Track 2 use the knobs instead");
    assert_eq!(rig.heard(), [1]);
    Ok(())
}

#[test]
fn what_does_not_change_the_sound_of_a_track_is_not_heard() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(1);
    rig.click("Track 1 colour brown");
    rig.harness.get_by_label("Track 1 instrument name").focus();
    rig.harness.run();
    let field = rig.harness.get_by_label("Track 1 instrument name");
    field.type_text("s");
    rig.harness.run();
    rig.click("Track 2 mute");
    rig.click("Track 1 duplicate sound");
    rig.click("Track 1 instrument");
    rig.click("Make a copy of Shakers…");
    assert_eq!(rig.heard(), Vec::<usize>::new());
    Ok(())
}

#[test]
fn neither_undo_nor_an_opened_pattern_is_heard() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("other.json");
    syzygy_document::storage::save(&path, &shared_shaker()?)?;
    let mut rig = Rig::new(four_tracks());
    rig.click("Track 1 sound");
    rig.click("Ride · Bow · Dark");
    rig.output.borrow_mut().calls.clear();
    rig.click("Undo");
    assert_eq!(rig.heard(), Vec::<usize>::new());
    rig.click("Redo");
    assert_eq!(rig.heard(), Vec::<usize>::new());
    rig.host.borrow_mut().answers.push_back(path);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    app.perform(MenuAction::Open, &ctx, Instant::now());
    // The change above is not saved.
    rig.harness.run();
    rig.click("Discard changes");
    assert_eq!(rig.harness.state().model, shared_shaker()?);
    assert_eq!(rig.heard(), Vec::<usize>::new());
    Ok(())
}

#[test]
fn while_the_groove_plays_only_listen_asks_for_a_stroke() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.harness.step();
    rig.output.borrow_mut().calls.clear();
    rig.open_panel(1);
    rig.click("Track 1 load preset");
    rig.click("Cowbell presets");
    rig.click("Cowbell · High");
    rig.click("Track 2 sound");
    rig.click("Hi-hat · Bow · Open");
    rig.click("New instrument");
    rig.click("Tom presets");
    rig.click("Tom · Mid · Centre");
    assert_eq!(rig.heard(), Vec::<usize>::new());
    rig.click("Track 1 listen");
    assert_eq!(rig.heard(), [0]);
    Ok(())
}

#[test]
fn with_play_in_the_same_moment_the_first_beat_is_struck_once() -> TestResult {
    // With room for Play, and with a Play that has to wait for it.
    for queue in [Queue::Open, Queue::Full(2)] {
        let mut rig = Rig::new(shared_shaker()?);
        let ctx = rig.harness.ctx.clone();
        let app = rig.harness.state_mut();
        app.model.set_sound(0, SoundChoice::builtin(1));
        app.hear_change(app.model.rows.first().map(|row| row.id));
        rig.output.borrow_mut().queue = queue;
        let app = rig.harness.state_mut();
        app.perform(MenuAction::TogglePlay, &ctx, Instant::now());
        for _ in 0..4 {
            advance(&rig.host, RETRY_INTERVAL);
            rig.harness.step();
        }
        assert!(calls(&rig.output).contains(&Call::Play));
        assert_eq!(rig.heard(), Vec::<usize>::new());
    }
    Ok(())
}

#[test]
fn a_press_that_ends_the_typing_and_asks_to_listen_is_one_stroke() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(1);
    let number = rig.harness.get_by(|node| {
        node.role() == egui::Role::SpinButton && node.label().as_deref() == Some("Track 1 stick")
    });
    number.click();
    rig.harness.run();
    rig.harness.event(egui::Event::Text("12".to_owned()));
    rig.harness.run();
    assert_eq!(rig.heard(), Vec::<usize>::new());
    let before = rig.harness.state().model.clone();
    let place = rig.harness.get_by_label("Track 1 listen").rect().center();
    for pressed in [true, false] {
        rig.harness.event(egui::Event::PointerMoved(place));
        rig.harness.event(egui::Event::PointerButton {
            pos: place,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        // One frame: a button that is held for long is not clicked.
        rig.harness.step();
    }
    rig.harness.run();
    assert_ne!(rig.harness.state().model, before);
    assert_eq!(rig.heard(), [0]);
    Ok(())
}

#[test]
fn a_change_that_is_undone_at_once_is_not_heard() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    let ctx = rig.harness.ctx.clone();
    let app = rig.harness.state_mut();
    app.model.set_sound(0, SoundChoice::builtin(1));
    let changed = app.model.clone();
    app.history.observe(
        &changed,
        syzygy_document::history::Gesture::Idle,
        Instant::now(),
    );
    app.hear_change(app.model.rows.first().map(|row| row.id));
    app.perform(MenuAction::Undo, &ctx, Instant::now());
    rig.harness.run();
    assert_eq!(rig.harness.state().model, shared_shaker()?);
    assert_eq!(rig.heard(), Vec::<usize>::new());
    Ok(())
}

#[test]
fn listen_says_again_why_nothing_can_be_heard() -> TestResult {
    let (mut app, _host) = silent_with_host();
    app.model = shared_shaker()?;
    let mut harness = window(app, 1100.0, egui::Theme::Dark);
    harness.set_size(egui::vec2(1100.0, 1200.0));
    harness.run();
    harness.get_by_label("Track 1 edit the instrument").click();
    harness.run();
    harness
        .get_by_label("Dismiss the notice about the sound output")
        .click();
    harness.run();
    assert!(harness.query_by_label_contains("No sound").is_none());
    // A change of the sound is no question about it.
    harness.get_by_label("Track 1 sound Dry 2").click();
    harness.run();
    assert!(harness.query_by_label_contains("No sound").is_none());
    harness.get_by_label("Track 1 listen").click();
    harness.run();
    assert!(harness.query_by_label_contains("No sound").is_some());
    Ok(())
}

#[test]
fn a_silent_track_cannot_be_listened_to() -> TestResult {
    let silent = "Silent: muted, or another track plays solo.";
    for button in ["Track 1 mute", "Track 2 solo"] {
        let mut rig = Rig::new(shared_shaker()?);
        rig.open_panel(1);
        rig.click("Track 1 listen");
        assert_eq!(rig.heard(), [0]);
        rig.click(button);
        let listen = rig.harness.get_by_label("Track 1 listen");
        assert!(listen.accesskit_node().is_disabled(), "{button}");
        rig.harness.get_by_label(silent);
        rig.click("Track 1 listen");
        assert_eq!(rig.heard(), Vec::<usize>::new(), "{button}");
    }
    Ok(())
}

fn waiting_to_listen() -> Result<Rig, Box<dyn Error>> {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(1);
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.output.borrow_mut().queue = Queue::Full(1);
    rig.harness.get_by_label("Track 1 listen").click_accesskit();
    rig.harness.step();
    assert_eq!(calls(&rig.output), []);
    Ok(rig)
}

#[test]
fn a_refused_listen_follows_the_sound_through_a_move_but_obeys_mute() -> TestResult {
    for (mute, expected) in [(false, vec![2]), (true, vec![])] {
        let mut rig = waiting_to_listen()?;
        let model = &mut rig.harness.state_mut().model;
        row_mut(model, 0)?.muted = mute;
        model.move_row(0, 2);
        rig.harness.run_steps(3);
        assert_eq!(rig.heard(), expected);
    }
    Ok(())
}

#[test]
fn a_refused_listen_does_not_follow_the_track_to_a_different_sound() -> TestResult {
    let mut rig = waiting_to_listen()?;
    rig.harness
        .get_by_label("Track 1 sound Dry 2")
        .click_accesskit();
    rig.harness.run_steps(3);
    let row = rig.harness.state().model.rows.first().ok_or("no track")?;
    assert_eq!(row.sound.variant, 1);
    assert_eq!(rig.heard(), Vec::<usize>::new());
    Ok(())
}

#[test]
fn stop_cancels_a_listen_that_the_queue_refused() -> TestResult {
    let mut rig = waiting_to_listen()?;
    rig.harness.get_by_label("Stop").click_accesskit();
    rig.harness.step();
    rig.harness.step();
    assert_eq!(calls(&rig.output), [Call::Stop]);
    Ok(())
}

#[test]
fn a_stroke_waits_for_room_in_the_queue_and_comes_after_the_sounds() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(1);
    for label in ["Track 1 listen", "Track 1 sound Dry 2"] {
        rig.output.borrow_mut().queue = Queue::Full(3);
        rig.click(label);
        rig.harness.run_steps(8);
        let sent = calls(&rig.output);
        let last = sent.last().ok_or("nothing sent")?;
        assert_eq!(*last, Call::Strike(0, Step::Accent), "{label}");
        assert_eq!(rig.heard(), [0], "{label}");
    }
    Ok(())
}

#[test]
fn a_stroke_that_waits_wakes_the_window() -> TestResult {
    let mut rig = Rig::new(shared_shaker()?);
    rig.open_panel(1);
    rig.output.borrow_mut().queue = Queue::Full(usize::MAX);
    rig.click("Track 1 listen");
    let delay = repaint_delay(&rig.harness).ok_or("the window sleeps")?;
    assert!(delay <= RETRY_INTERVAL, "{delay:?}");
    Ok(())
}

#[test]
fn a_loaded_file_is_heard_on_a_track_of_either_kind() -> TestResult {
    for track in [0, 1] {
        let mut rig = Rig::new(shared_shaker()?);
        let app = rig.harness.state_mut();
        app.set_custom_sound(track, "/nowhere/clap.wav".into());
        rig.harness.run();
        assert_eq!(rig.heard(), [track]);
    }
    Ok(())
}

#[test]
fn keyboard_focus_stays_on_the_transport_when_the_command_changes() {
    let mut rig = Rig::new(four_tracks());
    rig.harness.get_by_label("Play").focus();
    rig.harness.step();
    for (state, button) in [(Transport::Playing, "Stop"), (Transport::Stopped, "Play")] {
        rig.output.borrow_mut().transport = state;
        rig.harness.run_steps(2);
        assert!(
            rig.harness
                .get_by_label(button)
                .accesskit_node()
                .is_focused()
        );
    }
}

#[test]
fn a_press_on_stop_does_not_change_if_the_device_stops_during_the_frame() {
    let mut rig = Rig::new(four_tracks());
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.harness.step();
    rig.harness.get_by_label("Stop").click_accesskit();
    rig.output.borrow_mut().then = Some(Transport::Stopped);
    rig.harness.step();
    let sent = calls(&rig.output);
    assert_eq!(sent, [Call::Stop]);
}

#[test]
fn clicking_the_limb_warning_leaves_space_free_to_stop_playback() {
    let mut model = Model::default();
    model.set_sound(1, SoundChoice::builtin(2));
    let heading = syzygy_document::model::OverviewState::of(&model).summary();
    let mut rig = Rig::new(model);
    rig.harness.get_by_label(&heading).click();
    rig.harness.run();
    assert!(rig.harness.query_by_label("Next conflict").is_none());
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.harness.step();
    for _ in 0..2 {
        rig.harness.get_by_label("9 limb conflicts").click();
        for _ in 0..5 {
            rig.harness.step();
            assert!(!rig.harness.ctx.egui_wants_keyboard_input());
        }
    }
    rig.harness.get_by_label("Next conflict");
    rig.harness.key_press(egui::Key::Space);
    rig.harness.step();
    assert_eq!(calls(&rig.output), [Call::Stop]);
}

#[test]
fn a_press_on_stop_cannot_start_the_replacement_output() {
    let mut rig = Rig::new(four_tracks());
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.harness.step();
    rig.harness.get_by_label("Stop").click_accesskit();
    rig.replace_output();
}

#[test]
fn neither_listen_nor_a_sound_change_in_the_replacement_frame_plays_a_stroke() -> TestResult {
    for (label, chosen) in [("Track 1 listen", 0), ("Track 1 sound Dry 2", 1)] {
        let mut rig = Rig::new(shared_shaker()?);
        rig.open_panel(1);
        rig.harness.get_by_label(label).click_accesskit();
        rig.replace_output();
        let first = rig.harness.state().model.rows.first().ok_or("no track")?;
        assert_eq!(first.sound.variant, chosen);
        rig.click("Track 1 listen");
        assert_eq!(rig.heard(), [0]);
    }
    Ok(())
}

#[test]
fn a_refused_stroke_is_not_heard_on_a_replacement_output() {
    let mut rig = Rig::new(four_tracks());
    let app = rig.harness.state_mut();
    app.hear_change(app.model.rows.first().map(|row| row.id));
    rig.output.borrow_mut().queue = Queue::Full(1);
    rig.harness.step();
    assert_eq!(rig.output.borrow().queue, Queue::Open);

    rig.replace_output();
}

#[test]
fn a_stroke_that_cannot_be_sent_is_given_up() {
    // The device is lost, the audio fails, or the track is gone.
    let breaks: [fn(&mut Rig); 3] = [
        |rig| rig.output.borrow_mut().failed = true,
        |rig| rig.output.borrow_mut().queue = Queue::Broken,
        |rig| rig.harness.state_mut().model.remove_row(0),
    ];
    for break_it in breaks {
        let mut rig = Rig::new(four_tracks());
        let app = rig.harness.state_mut();
        app.hear_change(app.model.rows.first().map(|row| row.id));
        rig.harness
            .state_mut()
            .model
            .set_sound(0, syzygy_document::model::SoundChoice::builtin(1));
        break_it(&mut rig);
        rig.harness.step();
        assert_eq!(rig.harness.state_mut().playback.take_heard(), None);
        rig.output.borrow_mut().queue = Queue::Open;
        rig.harness.run_steps(3);
        assert_eq!(rig.heard(), Vec::<usize>::new());
    }
}

#[test]
fn listen_cannot_follow_a_same_frame_switch_or_deletion_of_the_shared_sound() -> TestResult {
    use super::test_support::delayed_click;
    for action in ["Track 1 sound Dry 2", "Track 3 remove the sound"] {
        let mut rig = Rig::new(shared_shaker()?);
        rig.open_panel(1);
        rig.open_panel(3);
        rig.output.borrow_mut().transport = Transport::Playing;
        rig.harness.run_steps(3);
        let presses =
            ["Track 1 listen", action].map(|s| delayed_click(rig.harness.get_by_label(s)));
        rig.harness.input_mut().events.extend(presses);
        rig.harness.run_steps(3);
        let row = rig.harness.state().model.rows.first().ok_or("lost track")?;
        assert_eq!(row.selected_sound().name.as_str(), "Dry 2");
        assert!(rig.heard().is_empty(), "{action}");
        rig.harness.get_by_label("Track 1 listen").click_accesskit();
        rig.harness.run_steps(3);
        assert_eq!(rig.heard(), [0]);
    }
    Ok(())
}

#[test]
fn a_delayed_listen_cannot_switch_between_a_track_wav_and_its_stand_in() -> TestResult {
    use super::test_support::{delayed_click, write_wav};
    let directory = tempfile::tempdir()?;
    let wav = write_wav(directory.path(), "mine.wav")?;
    let mut model = shared_shaker()?;
    model.set_sound(0, SoundChoice::file(wav.clone()));
    let mut rig = Rig::new(model);
    rig.open_panel(1);
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.harness.run_steps(3);

    for (action, expected) in [
        ("Track 1 sound Dry", SoundChoice::builtin(0)),
        ("Undo", SoundChoice::file(wav)),
    ] {
        let press = delayed_click(rig.harness.get_by_label("Track 1 listen"));
        rig.click(action);
        let row = rig.harness.state().model.rows.first().ok_or("lost track")?;
        assert_eq!(row.sound, expected);
        rig.output.borrow_mut().calls.clear();
        rig.harness.event(press);
        rig.harness.run_steps(3);
        assert!(rig.heard().is_empty(), "{action}");
        rig.click("Track 1 listen");
        assert_eq!(rig.heard(), [0], "{action}");
    }
    Ok(())
}

#[test]
fn listen_cannot_follow_a_preset_chosen_in_the_same_slot_and_frame() -> TestResult {
    use super::test_support::delayed_click;
    for number in [1, 3] {
        let mut rig = Rig::new(shared_ride(2)?);
        rig.open_panel(1);
        if number == 3 {
            rig.open_panel(3);
        }
        rig.output.borrow_mut().transport = Transport::Playing;
        rig.harness.run_steps(3);
        rig.click(&format!("Track {number} load preset"));
        let presses = ["Track 1 listen", "Ride · Bell · Ping"]
            .map(|s| delayed_click(rig.harness.get_by_label(s)));
        rig.harness.input_mut().events.extend(presses);
        rig.harness.run_steps(3);
        let row = rig.harness.state().model.rows.first().ok_or("lost track")?;
        assert_eq!(row.selected_sound().key.number(), 53);
        assert!(
            rig.heard().is_empty(),
            "heard a new preset from track {number}"
        );
        rig.harness.get_by_label("Track 1 listen").click_accesskit();
        rig.harness.run_steps(3);
        assert_eq!(rig.heard(), [0]);
    }
    Ok(())
}

#[test]
fn a_refused_listen_survives_a_new_preset_on_other_tracks() -> TestResult {
    let mut model = shared_ride(2)?;
    row_mut(&mut model, 1)?.set_instrument(Arc::new(shaker()?));
    let mut rig = Rig::new(model);
    rig.open_panel(1);
    rig.open_panel(2);
    rig.click("Track 1 load preset");
    rig.output.borrow_mut().transport = Transport::Playing;
    rig.output.borrow_mut().queue = Queue::Full(1);
    rig.harness.get_by_label("Track 2 listen").click_accesskit();
    rig.harness.step();
    assert_eq!(calls(&rig.output), []);

    // The shared ride changes on tracks 1 and 3 before the retry.
    rig.harness
        .get_by_label("Ride · Bell · Ping")
        .click_accesskit();
    rig.harness.run_steps(5);
    for index in [0, 2] {
        let row = rig
            .harness
            .state()
            .model
            .rows
            .get(index)
            .ok_or("no track")?;
        assert_eq!(row.selected_sound().key.number(), 53);
    }
    assert_eq!(rig.heard(), [1]);
    Ok(())
}
