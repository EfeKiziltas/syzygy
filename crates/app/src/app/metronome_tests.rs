//! Tests of the metronome in the window: its controls, the count-in, and what is kept.

use std::error::Error;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use eframe::egui::{self, accesskit::Toggled};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::{ClickSound, CountIn, Transport};
use syzygy_engine::{BeatsPerBar, Tempo};

use super::DrumApp;
use super::redraw::MAX_WAIT;
use super::test_support::{calls, harness_for, mouse_button, quiet, quit, space_bar, with_sound};
use super::ui_tests::{Painted, painted, repaint_delay, tall};
use crate::audio_link::RECONNECT_INTERVAL;
use crate::fake::{self, Call, FakeHost, Queue, SharedHost, SharedOutput};
use crate::theme;
use syzygy::notice::{Level, Topic};
use syzygy_document::metronome::MetronomeChoice;
use syzygy_document::settings::{FILE_NAME, Settings, SettingsFile};
use syzygy_document::volume::Volume;

type TestResult = Result<(), Box<dyn Error>>;

/// A window with a sound output, drawn once, with what it was told until then forgotten.
fn window() -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
    let (app, output, host) = with_sound();
    let mut harness = harness_for(app);
    harness.run();
    output.borrow_mut().calls.clear();
    (harness, output, host)
}

/// A host without a sound output, whose own files are in `folder`.
fn host_in(folder: &Path) -> SharedHost {
    let host = fake::host([]);
    host.borrow_mut().data_folder = Some(folder.to_owned());
    host
}

fn launch(host: &SharedHost) -> DrumApp {
    DrumApp::new(Box::new(FakeHost(Rc::clone(host))))
}

fn click(harness: &mut Harness<'static, DrumApp>, label: &str) {
    harness.get_by_label(label).click();
    harness.run();
}

fn set(harness: &mut Harness<'static, DrumApp>, label: &str, value: f64) {
    harness.get_by_label(label).set_value_accesskit(value);
    harness.run();
}

fn switched_on() -> MetronomeChoice {
    MetronomeChoice {
        on: true,
        ..MetronomeChoice::default()
    }
}

/// What the output is told of a metronome that is set like this.
fn told(choice: MetronomeChoice) -> Call {
    Call::Metronome(choice.to_play(44_100))
}

/// What is kept in `folder` for the next launch.
fn kept(folder: &Path) -> Settings {
    SettingsFile::open(Some(folder.join(FILE_NAME))).0
}

const CONTROLS: [&str; 5] = [
    "Metronome sound",
    "Metronome volume",
    "Metronome beats in a bar",
    "Metronome count-in",
    "Click while playing",
];

#[test]
fn while_it_is_off_nothing_is_different() {
    let (mut harness, output, _host) = window();
    for label in CONTROLS {
        assert!(harness.query_by_label(label).is_none(), "{label}");
    }
    click(&mut harness, "Play");
    assert_eq!(calls(&output), [Call::Play]);
}

#[test]
fn the_switch_explains_where_to_set_a_count_in() {
    let (mut harness, _, _host) = window();
    harness.get_by_label("Metronome").hover();
    harness.run_steps(8);
    harness.get_by_label("Set a count-in, a click while playing, or both");
}

#[test]
fn the_switch_shows_what_can_be_set_and_takes_it_away() {
    let (mut harness, output, _host) = window();
    click(&mut harness, "Metronome");
    for label in CONTROLS {
        assert!(harness.query_by_label(label).is_some(), "{label}");
    }
    click(&mut harness, "Metronome");
    for label in CONTROLS {
        assert!(harness.query_by_label(label).is_none(), "{label}");
    }
    assert_eq!(calls(&output), [told(switched_on()), Call::Metronome(None)]);
}

#[test]
fn everything_that_can_be_set_reaches_the_output() -> TestResult {
    let (mut harness, output, _host) = window();
    let mut expected = switched_on();
    click(&mut harness, "Metronome");
    click(&mut harness, "Metronome sound");
    click(&mut harness, "Wood block");
    expected.sound = ClickSound::WoodBlock;
    assert!(calls(&output).contains(&told(expected)));
    set(&mut harness, "Metronome volume", 30.0);
    expected.volume = Volume::clamped(30);
    assert_eq!(calls(&output).last(), Some(&told(expected)));
    set(&mut harness, "Metronome beats in a bar", 7.0);
    expected.beats_per_bar = BeatsPerBar::new(7).ok_or("no bar of 7")?;
    assert_eq!(calls(&output).last(), Some(&told(expected)));
    click(&mut harness, "Metronome count-in");
    click(&mut harness, "2 bars");
    expected.count_in = CountIn::TwoBars;
    assert_eq!(calls(&output).last(), Some(&told(expected)));
    click(&mut harness, "Click while playing");
    expected.while_playing = false;
    assert_eq!(calls(&output).last(), Some(&told(expected)));
    assert_eq!(harness.state().settings.metronome, expected);
    Ok(())
}

#[test]
fn a_disabled_click_cannot_silence_the_metronome_after_a_count_in() {
    let (mut h, output, _) = window();
    for label in ["Metronome", "Metronome count-in", "Off"] {
        click(&mut h, label);
    }
    let label = "Click while playing";
    let switch = h.get_by_label(label);
    assert!(switch.accesskit_node().is_disabled());
    let old = super::test_support::delayed_click(switch);
    click(&mut h, "Metronome count-in");
    click(&mut h, "2 bars");
    output.borrow_mut().calls.clear();
    h.event(old);
    h.run();
    assert!(h.state().settings.metronome.while_playing);
    assert_eq!(calls(&output), []);
    h.get_by_label(label).click_accesskit();
    h.run();
    assert!(!h.state().settings.metronome.while_playing);
    assert_eq!(calls(&output), [told(h.state().settings.metronome)]);
}

#[test]
fn without_a_count_in_it_has_to_click_and_the_choice_is_remembered() {
    let (mut harness, output, _host) = window();
    let shown = |harness: &Harness<'static, DrumApp>| {
        let switch = harness.get_by_label("Click while playing");
        let node = switch.accesskit_node();
        (node.toggled() == Some(Toggled::True), !node.is_disabled())
    };
    click(&mut harness, "Metronome");
    assert_eq!(shown(&harness), (true, true));
    click(&mut harness, "Click while playing");
    assert_eq!(shown(&harness), (false, true));
    for (count_in, is_shown) in [("Off", (true, false)), ("2 bars", (false, true))] {
        click(&mut harness, "Metronome count-in");
        click(&mut harness, count_in);
        assert_eq!(shown(&harness), is_shown, "{count_in}");
        output.borrow_mut().calls.clear();
        if count_in == "Off" {
            click(&mut harness, "Click while playing");
            assert_eq!(calls(&output), []);
        }
    }
    assert!(!harness.state().settings.metronome.while_playing);
}

#[test]
fn the_arrow_keys_change_the_length_of_a_bar_by_one_beat() {
    let (mut harness, _output, _host) = window();
    click(&mut harness, "Metronome");
    harness.get_by_label("Metronome beats in a bar").focus();
    harness.run();
    for (key, counts) in [
        (egui::Key::ArrowUp, 5),
        (egui::Key::ArrowUp, 6),
        (egui::Key::ArrowDown, 5),
    ] {
        harness.key_press(key);
        harness.run();
        let beats = harness.state().settings.metronome.beats_per_bar;
        assert_eq!(beats.get(), counts);
    }
}

/// A length of a bar has so few values that each needs some way of the mouse, and a
/// tempo so many that they must not.
#[test]
fn a_number_is_dragged_past_no_value_of_a_short_range_and_fast_in_a_long_one() {
    let (mut harness, _output, _host) = window();
    click(&mut harness, "Metronome");
    let dragged = |harness: &mut Harness<'static, DrumApp>, label: &str| {
        let mut at = harness.get_by_label(label).rect().center();
        harness.drag_at(at);
        harness.step();
        let mut seen = Vec::new();
        for _ in 0..20 {
            at.x += 4.0;
            harness.hover_at(at);
            harness.step();
            let app = harness.state();
            let beats = app.settings.metronome.beats_per_bar.get();
            seen.push((u16::from(beats), app.model.bpm.bpm()));
        }
        harness.drop_at(at);
        harness.run();
        seen
    };
    let beats = dragged(&mut harness, "Metronome beats in a bar");
    let mut beats: Vec<_> = beats.into_iter().map(|(beats, _)| beats).collect();
    beats.dedup();
    let last = beats.last().copied().unwrap_or_default();
    assert_eq!(beats, (4..=last).collect::<Vec<_>>());
    assert!((9..=12).contains(&last), "{last}");
    let before = harness.state().model.bpm.bpm();
    let tempo = dragged(&mut harness, "Tempo in beats per minute");
    let last = tempo.last().map_or(0, |(_, tempo)| *tempo);
    assert!((before + 70..=before + 80).contains(&last), "{last}");
}

#[test]
fn a_typed_length_of_a_bar_counts_once_it_is_complete() {
    let (mut harness, output, _host) = window();
    click(&mut harness, "Metronome");
    let beats = |harness: &Harness<'static, DrumApp>| {
        harness.state().settings.metronome.beats_per_bar.get()
    };
    for (typed, counts) in [("12", 12), ("99", 16)] {
        let before = beats(&harness);
        harness.get_by_label("Metronome beats in a bar").click();
        harness.run_steps(5);
        output.borrow_mut().calls.clear();
        for digit in typed.chars() {
            harness.event(egui::Event::Text(digit.to_string()));
            harness.run_steps(2);
        }
        assert_eq!(beats(&harness), before);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(5);
        assert_eq!(beats(&harness), counts);
        assert_eq!(calls(&output).len(), 1);
    }
}

#[test]
fn another_sound_is_heard_once_while_nothing_plays() {
    let (mut harness, output, _host) = window();
    click(&mut harness, "Metronome");
    assert!(!calls(&output).contains(&Call::Click));
    click(&mut harness, "Metronome sound");
    click(&mut harness, "Beep");
    let mut beep = switched_on();
    beep.sound = ClickSound::Beep;
    let wanted = [told(switched_on()), told(beep), Call::Click];
    assert_eq!(calls(&output), wanted);
    // Picked again, it is no change.
    click(&mut harness, "Metronome sound");
    click(&mut harness, "Beep");
    assert_eq!(calls(&output), wanted);
    for transport in [Transport::CountingIn, Transport::Playing] {
        output.borrow_mut().transport = transport;
        harness.run_steps(2);
        output.borrow_mut().calls.clear();
        harness.state_mut().settings.metronome.sound = ClickSound::Beep;
        harness.run_steps(2);
        harness.get_by_label("Metronome sound").click();
        harness.run_steps(2);
        harness.get_by_label("Wood block").click();
        harness.run_steps(3);
        let heard = calls(&output);
        assert!(!heard.contains(&Call::Click), "{transport:?}");
        assert!(matches!(heard.last(), Some(Call::Metronome(Some(_)))));
    }
}

/// The new metronome fits in the queue, but the preview that follows it does not.
fn refused_click() -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
    let (mut harness, output, host) = window();
    click(&mut harness, "Metronome");
    click(&mut harness, "Metronome sound");
    output.borrow_mut().calls.clear();
    output.borrow_mut().queue = Queue::FullAfter(1);
    harness.get_by_label("Beep").click();
    harness.step();
    assert!(matches!(
        calls(&output).as_slice(),
        [Call::Metronome(Some(_))]
    ));
    (harness, output, host)
}

#[test]
fn a_click_that_was_refused_is_heard_later() {
    let (mut harness, output, host) = refused_click();
    fake::advance(&host, Duration::from_secs(1));
    harness.run();
    let heard = calls(&output);
    assert_eq!(heard.last(), Some(&Call::Click));
    assert_eq!(heard.len(), 2);
}

/// The replacement gets the same settings, but starts in silence.
fn check_replacement(harness: &mut Harness<'static, DrumApp>, host: &SharedHost) {
    let next = fake::output();
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
    fake::advance(host, RECONNECT_INTERVAL);
    harness.run_steps(4);
    let received = calls(&next);
    assert!(received.contains(&told(harness.state().settings.metronome)));
    assert!(!received.contains(&Call::Play));
    assert!(!received.contains(&Call::Click));
}

#[test]
fn a_refused_click_is_not_heard_on_an_immediate_replacement() {
    let (mut harness, output, host) = refused_click();
    output.borrow_mut().failed = true;
    check_replacement(&mut harness, &host);
}

#[test]
fn a_refused_click_is_not_heard_when_an_output_returns_later() {
    let (mut harness, output, host) = refused_click();
    output.borrow_mut().failed = true;
    // Keep the click pending through the frame without an output. Otherwise
    // that frame alone would drop it, even if reconnect kept every preview.
    let pos = egui::pos2(1.0, 1.0);
    harness
        .input_mut()
        .events
        .extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
    harness.step();
    assert!(harness.state().audio.searching());
    harness.input_mut().events.push(mouse_button(pos, false));
    check_replacement(&mut harness, &host);
}

/// Press Space with the mouse down on Beep. Releasing it will pick the sound.
fn play_with_beep_pressed(
    queue: Queue,
) -> (
    Harness<'static, DrumApp>,
    SharedOutput,
    SharedHost,
    egui::Pos2,
) {
    let (mut harness, output, host) = window();
    click(&mut harness, "Metronome");
    click(&mut harness, "Metronome sound");
    let pos = harness.get_by_label("Beep").rect().center();
    output.borrow_mut().calls.clear();

    output.borrow_mut().queue = queue;
    harness.input_mut().events.extend([
        egui::Event::PointerMoved(pos),
        mouse_button(pos, true),
        space_bar(),
    ]);
    harness.step();
    (harness, output, host, pos)
}

/// Let a refused preview through if one was queued.
fn check_quiet_count(
    harness: &mut Harness<'static, DrumApp>,
    output: &SharedOutput,
    host: &SharedHost,
) {
    output.borrow_mut().calls.clear();
    output.borrow_mut().transport = Transport::CountingIn;
    fake::advance(host, Duration::from_millis(100));
    harness.run_steps(3);
    assert_eq!(calls(output), Vec::new());
}

#[test]
fn picking_a_sound_while_play_waits_adds_no_click_to_the_count() {
    let (mut harness, output, host, pos) = play_with_beep_pressed(Queue::Full(1));
    assert_eq!(calls(&output), Vec::new());
    assert!(
        harness
            .state()
            .audio
            .retry_wait(host.borrow().clock)
            .is_some()
    );

    // Let go on Beep. The new setting and Play fit, but a preview would have
    // to wait until the count is under way.
    output.borrow_mut().queue = Queue::FullAfter(2);
    harness.input_mut().events.push(mouse_button(pos, false));
    harness.step();
    let mut choice = switched_on();
    choice.sound = ClickSound::Beep;
    assert_eq!(calls(&output), [told(choice), Call::Play]);
    check_quiet_count(&mut harness, &output, &host);
}

#[test]
fn picking_a_sound_after_play_but_before_the_first_buffer_adds_no_click() {
    for queue in [Queue::Open, Queue::Full(1)] {
        let (mut harness, output, host, pos) = play_with_beep_pressed(queue);
        // Even a retried Play has now been accepted, but the output still
        // reports Stopped until the audio thread publishes its first buffer.
        harness.step();
        assert_eq!(calls(&output), [Call::Play]);
        output.borrow_mut().queue = Queue::FullAfter(1);
        harness.input_mut().events.push(mouse_button(pos, false));
        harness.step();
        let mut choice = switched_on();
        choice.sound = ClickSound::Beep;
        assert_eq!(calls(&output), [Call::Play, told(choice)]);
        check_quiet_count(&mut harness, &output, &host);
    }
}

#[test]
fn play_goes_after_a_metronome_of_the_same_frame() {
    for queue in [Queue::Open, Queue::Full(1)] {
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        output.borrow_mut().queue = queue;
        // Both at once: the test window would draw a frame between two clicks.
        app.settings.metronome = switched_on();
        app.toggle_play();
        harness_for(app).run_steps(3);
        let wanted = [told(switched_on()), Call::Play];
        assert_eq!(calls(&output), wanted, "{queue:?}");
    }
}

#[test]
fn space_on_the_switch_ticks_it_and_does_not_play() {
    let (mut harness, output, _host) = window();
    harness.get_by_label("Metronome").focus();
    harness.step();
    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(calls(&output), [told(switched_on())]);
}

#[test]
fn a_count_in_shows_its_number_and_no_track_moves() {
    let (app, output, _host) = with_sound();
    let mut harness = tall(app);
    click(&mut harness, "Metronome");
    set(&mut harness, "Metronome beats in a bar", 3.0);
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::CountingIn;
        state.start = -6.0;
        state.position = -4.5;
    }
    harness.step();
    assert!(harness.query_by_label("Count-in 2").is_some());
    {
        let mut state = output.borrow_mut();
        state.position = -1.5;
    }
    harness.step();
    assert!(harness.query_by_label("Last bar · 2").is_some());
    assert!(harness.query_by_label("Stop").is_some());
    // Neither on a track nor on the overview.
    let ring = theme::playhead_ring(egui::Theme::Dark);
    let playheads = |harness: &Harness<'static, DrumApp>| {
        let (lines, boxes) = painted(harness);
        let rings = boxes.iter().filter(|drawn| drawn.stroke == ring).count();
        let line = |line: &&Painted| {
            line.width.to_bits() == ring.width.to_bits() && line.colour == ring.color
        };
        (rings, lines.iter().filter(line).count())
    };
    assert_eq!(playheads(&harness), (0, 0));
    // The tracks have started, but what is heard is still the last beat of the count.
    {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = 0.1;
        state.latency = Some(Duration::from_millis(300));
    }
    harness.step();
    assert!(harness.query_by_label("Last bar · 3").is_some());
    assert_eq!(playheads(&harness), (0, 0));
    output.borrow_mut().position = 1.6;
    harness.step();
    assert!(harness.query_by_label("Beat 2").is_some());
    assert_eq!(playheads(&harness), (4, 1));
}

#[test]
fn play_is_stop_while_it_counts() {
    let (mut harness, output, _host) = window();
    output.borrow_mut().transport = Transport::CountingIn;
    harness.step();
    harness.key_press(egui::Key::Space);
    harness.run_steps(2);
    assert_eq!(calls(&output), [Call::Stop]);
}

#[test]
fn a_play_that_was_refused_is_done_once_it_counts() {
    let (mut harness, output, host) = window();
    output.borrow_mut().queue = Queue::Full(1);
    harness.get_by_label("Play").click();
    harness.step();
    output.borrow_mut().transport = Transport::CountingIn;
    fake::advance(&host, Duration::from_secs(1));
    harness.run_steps(3);
    // It counts, so Play was heard: another one would start the count again.
    assert_eq!(calls(&output), []);
}

/// The tracks start together when the count is over, whatever was changed before.
#[test]
fn a_tempo_change_while_it_counts_puts_no_track_out_of_line() -> TestResult {
    let (mut app, output, _host) = with_sound();
    app.model.set_own_bpm(0, Some(Tempo::new(80)?));
    let mut harness = harness_for(app);
    for (transport, lost) in [(Transport::CountingIn, false), (Transport::Playing, true)] {
        output.borrow_mut().transport = transport;
        harness.step();
        let bpm = f64::from(harness.state().model.bpm.bpm()) + 10.0;
        let tempo = harness.get_by_label("Tempo in beats per minute");
        tempo.set_value_accesskit(bpm);
        harness.run_steps(2);
        assert!(!harness.state().playback.has_lost_alignment());
        if lost {
            let model = &harness.state().model;
            let mut state = output.borrow_mut();
            state.tempo = model.bpm;
            let cell = fake::cell(model.rows.first().ok_or("row")?);
            state.cells = vec![cell];
            state.track_tempos = vec![Tempo::new(80)?];
            state.track_positions = vec![80.0 / 110.0];
            state.shifted = vec![cell.0];
            state.position = 1.0;
            drop(state);
            harness.step();
        }
        assert_eq!(harness.state().playback.has_lost_alignment(), lost);
    }
    Ok(())
}

#[test]
fn the_pattern_lines_up_in_the_bars_that_are_counted() {
    let (mut harness, _output, _host) = window();
    click(&mut harness, "Metronome");
    set(&mut harness, "Metronome beats in a bar", 7.0);
    let text = harness.query_by_label_contains("of 7/4");
    assert!(text.is_some());
    click(&mut harness, "Metronome");
    assert!(harness.query_by_label_contains("of 4/4").is_some());
}

#[test]
fn undo_and_the_pattern_do_not_know_it() {
    let (mut harness, _output, _host) = window();
    let before = harness.state().model.clone();
    click(&mut harness, "Metronome");
    set(&mut harness, "Metronome volume", 30.0);
    let app = harness.state();
    assert_eq!(app.model, before);
    assert!(!app.history.can_undo());
    assert!(!app.save_point.has_new_edits(&app.model));
}

#[test]
fn it_is_set_as_it_was_at_the_next_launch() -> TestResult {
    let folder = tempfile::tempdir()?;
    let host = host_in(folder.path());
    let mut harness = harness_for(launch(&host));
    click(&mut harness, "Metronome");
    set(&mut harness, "Metronome volume", 30.0);
    // While the app runs: a crash does not lose it.
    let mut choice = switched_on();
    choice.volume = Volume::clamped(30);
    assert_eq!(kept(folder.path()).metronome, choice);
    let output = fake::output();
    let host = host_in(folder.path());
    host.borrow_mut().outputs.push_back(Ok(Rc::clone(&output)));
    let app = launch(&host).with_autoplay(true);
    assert_eq!(app.settings.metronome, choice);
    // Play has to find it.
    let heard = calls(&output);
    let place = |call: &Call| heard.iter().position(|heard| heard == call);
    let metronome = place(&told(choice)).ok_or("no metronome")?;
    assert!(metronome < place(&Call::Play).ok_or("no Play")?);
    Ok(())
}

#[test]
fn a_slider_is_kept_when_it_is_let_go() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut harness = harness_for(launch(&host_in(folder.path())));
    harness.run();
    click(&mut harness, "Metronome");
    let before = kept(folder.path());
    let slider = harness.get_by_label("Metronome volume").rect();
    harness.drag_at(slider.center());
    harness.step();
    harness.hover_at(slider.left_center() + egui::vec2(2.0, 0.0));
    harness.run_steps(2);
    let dragged = harness.state().settings;
    assert_ne!(dragged, before);
    assert_eq!(kept(folder.path()), before);
    harness.drop_at(slider.left_center() + egui::vec2(2.0, 0.0));
    harness.run();
    assert_eq!(kept(folder.path()), harness.state().settings);
    Ok(())
}

#[test]
fn what_changed_last_is_kept_when_the_app_ends() -> TestResult {
    let folder = tempfile::tempdir()?;
    let mut app = launch(&host_in(folder.path()));
    app.settings.metronome = switched_on();
    quit(&mut app);
    assert_eq!(kept(folder.path()).metronome, switched_on());
    Ok(())
}

#[test]
fn settings_that_cannot_be_read_are_said_and_left_alone() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join(FILE_NAME);
    std::fs::write(&path, "nonsense")?;
    let mut harness = harness_for(launch(&host_in(folder.path())));
    let told = |harness: &Harness<'static, DrumApp>| {
        let notice = harness.state().notices.about(Topic::Storage);
        notice.map_or_default(|notice| notice.text.clone())
    };
    let text = told(&harness);
    assert!(text.starts_with("Settings: the file is broken"), "{text}");
    assert!(
        text.contains("Move settings.json aside and start Syzygy again"),
        "{text}"
    );
    click(&mut harness, "Metronome");
    assert_eq!(std::fs::read_to_string(&path)?, "nonsense");
    assert_eq!(told(&harness), text);
    Ok(())
}

#[test]
fn settings_that_cannot_be_kept_are_said_once_until_they_are() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join(FILE_NAME);
    let mut harness = harness_for(launch(&host_in(folder.path())));
    harness.run();
    // A folder is where the file is to go.
    std::fs::create_dir(&path)?;
    click(&mut harness, "Metronome");
    let notice = harness.state_mut().notices.take(Topic::Settings);
    let notice = notice.ok_or("nothing was said")?;
    assert_eq!(notice.level, Level::Error);
    let text = notice.text;
    assert!(text.starts_with("Cannot keep the settings: "), "{text}");
    harness.run_steps(3);
    assert!(harness.state().notices.about(Topic::Settings).is_none());
    // The next change is refused as well, for the same reason. It is not news.
    set(&mut harness, "Metronome volume", 30.0);
    assert!(harness.state().notices.about(Topic::Settings).is_none());
    std::fs::remove_dir(&path)?;
    set(&mut harness, "Metronome volume", 40.0);
    std::fs::remove_file(&path)?;
    std::fs::create_dir(&path)?;
    set(&mut harness, "Metronome volume", 50.0);
    assert!(harness.state().notices.about(Topic::Settings).is_some());
    std::fs::remove_dir(&path)?;
    set(&mut harness, "Metronome volume", 60.0);
    assert!(harness.state().notices.about(Topic::Settings).is_none());
    Ok(())
}

#[test]
fn settings_that_could_not_be_kept_are_tried_again_when_the_app_ends() -> TestResult {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join(FILE_NAME);
    let mut harness = harness_for(launch(&host_in(folder.path())));
    harness.run();
    std::fs::create_dir(&path)?;
    click(&mut harness, "Metronome");
    std::fs::remove_dir(&path)?;
    harness.run_steps(3);
    assert!(!path.exists());
    quit(harness.state_mut());
    assert_eq!(kept(folder.path()).metronome, switched_on());
    Ok(())
}

#[test]
fn its_controls_are_in_the_window_at_every_size() {
    for size in [crate::OPENING_SIZE, crate::MIN_SIZE] {
        let mut harness = harness_for(quiet());
        harness.set_size(size);
        harness.run();
        let files = |harness: &Harness<'static, DrumApp>| harness.get_by_label("Open…").rect();
        let top = files(&harness).top();
        click(&mut harness, "Metronome");
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        for label in CONTROLS.iter().chain(&["Metronome", "Redo"]) {
            let rect = harness.get_by_label(label).rect();
            assert!(window.contains_rect(rect), "{label} at {size}: {rect}");
        }
        assert!(files(&harness).top() > top);
        // Switched off, it takes no room.
        click(&mut harness, "Metronome");
        assert!((files(&harness).top() - top).abs() < f32::EPSILON);
    }
}

#[test]
fn the_window_wakes_by_itself_while_it_counts() {
    let (mut harness, output, _host) = window();
    let mut state = output.borrow_mut();
    state.transport = Transport::CountingIn;
    (state.start, state.position) = (-4.0, -4.0);
    drop(state);
    harness.run_steps(5);
    let wait = repaint_delay(&harness).unwrap_or(Duration::MAX);
    assert!(wait <= MAX_WAIT, "{wait:?}");
}

#[test]
fn a_stop_that_was_refused_while_it_counts_is_sent_again() {
    let (mut harness, output, _host) = window();
    output.borrow_mut().transport = Transport::CountingIn;
    harness.step();
    output.borrow_mut().queue = Queue::Full(1);
    harness.key_press(egui::Key::Space);
    harness.run_steps(3);
    assert_eq!(calls(&output), [Call::Stop]);
}

/// Nothing plays without a sound output, so there is nothing to put out of line.
#[test]
fn a_tempo_change_without_an_output_puts_no_track_out_of_line() -> TestResult {
    let mut app = quiet();
    app.model.set_own_bpm(0, Some(Tempo::new(80)?));
    let mut harness = harness_for(app);
    harness.step();
    let tempo = harness.get_by_label("Tempo in beats per minute");
    tempo.set_value_accesskit(110.0);
    harness.run_steps(2);
    assert_eq!(harness.state().model.bpm, Tempo::new(110)?);
    assert!(!harness.state().playback.has_lost_alignment());
    // It only looks for an output, once a second.
    harness.run_steps(5);
    assert_eq!(repaint_delay(&harness), Some(RECONNECT_INTERVAL));
    Ok(())
}

#[test]
fn a_list_says_what_is_chosen() {
    let (mut harness, _output, _host) = window();
    click(&mut harness, "Metronome");
    for (list, one, other) in [
        ("Metronome sound", "Wood block", "Beep"),
        ("Metronome count-in", "2 bars", "Off"),
    ] {
        click(&mut harness, list);
        click(&mut harness, one);
        assert_eq!(harness.get_by_label(list).value().as_deref(), Some(one));
        click(&mut harness, list);
        let chosen = |label| harness.get_by_label(label).accesskit_node().toggled();
        assert_eq!(chosen(one), Some(Toggled::True));
        assert_eq!(chosen(other), Some(Toggled::False));
        harness.key_press(egui::Key::Escape);
        harness.run();
    }
}

#[test]
fn a_typed_volume_counts_once_it_is_complete() {
    let (mut harness, _output, _host) = window();
    click(&mut harness, "Metronome");
    let volume =
        |harness: &Harness<'static, DrumApp>| harness.state().settings.metronome.volume.percent();
    let slider = harness.get_by_label("Metronome volume").rect();
    // The number is at the right end of the slider.
    let number = slider.right_center() - egui::vec2(12.0, 0.0);
    harness.drag_at(number);
    harness.drop_at(number);
    harness.run_steps(5);
    for digit in ["3", "5"] {
        harness.event(egui::Event::Text(digit.to_owned()));
        harness.run_steps(2);
        assert_eq!(volume(&harness), 80);
    }
    harness.key_press(egui::Key::Enter);
    harness.run_steps(5);
    assert_eq!(volume(&harness), 35);
}

#[test]
fn a_refused_bar_change_cannot_renumber_the_count() {
    let (mut h, out, _) = window();
    click(&mut h, "Metronome");
    set(&mut h, "Metronome beats in a bar", 3.0);
    {
        let mut state = out.borrow_mut();
        state.transport = Transport::CountingIn;
        state.start = -3.0;
        state.position = -2.5;
        state.queue = Queue::Full(100);
        state.calls.clear();
    }
    h.run();
    assert!(h.query_by_label("Last bar · 1").is_some());
    set(&mut h, "Metronome beats in a bar", 7.0);
    click(&mut h, "Metronome");
    assert_eq!(out.borrow().calls, []);
    assert!(
        h.query_by_label("Last bar · 1").is_some(),
        "count 5? {}",
        h.query_by_label("Last bar · 5").is_some()
    );
}

#[test]
fn retrying_a_new_bar_keeps_the_number_until_the_click_arrives() {
    let (mut h, out, host) = window();
    click(&mut h, "Metronome");
    set(&mut h, "Metronome beats in a bar", 3.0);
    {
        let mut state = out.borrow_mut();
        state.transport = Transport::CountingIn;
        state.start = -3.0;
        state.position = -2.5;
        state.queue = Queue::Full(100);
        state.calls.clear();
    }
    set(&mut h, "Metronome beats in a bar", 7.0);
    assert_eq!(out.borrow().calls, []);
    assert!(h.query_by_label("Last bar · 1").is_some());
    out.borrow_mut().queue = Queue::Open;
    fake::advance(&host, Duration::from_millis(100));
    h.run();
    assert_eq!(out.borrow().calls, [told(h.state().settings.metronome)]);
    assert!(h.query_by_label("Last bar · 1").is_some());
    {
        let mut state = out.borrow_mut();
        state.count_bar = BeatsPerBar::new(7);
        state.position = -2.0;
    }
    h.run();
    assert!(h.query_by_label("Last bar · 6").is_some());
    click(&mut h, "Metronome");
    assert!(h.query_by_label("Last bar · 6").is_some());
    {
        let mut state = out.borrow_mut();
        state.position = 0.0;
        state.transport = Transport::Playing;
        state.count_bar = None;
    }
    h.run();
    assert!(h.query_by_label("Beat 1").is_some());
}
