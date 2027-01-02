//! Tests that need a sound card or a GPU. They are `#[ignore]`d, so a normal
//! `cargo test` skips them, and this file is left out of the coverage
//! measurement (see `COVERAGE.md`).

use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use syzygy::notice::{Notice, Topic};
use syzygy_audio::Transport;
use syzygy_document::model::{EqChoice, StepChoice, StripChoice};
use syzygy_engine::{Instrument, Tempo};

use super::DrumApp;
use super::test_support::starter_at;
use crate::fake::{self, FakeHost};
use crate::host::{AudioOutput, FileRequest, Host, Suggestion};
use crate::{NativeHost, OPENING_SIZE, theme};
use syzygy_document::fixtures::{row_mut, sixteenths};

/// The real machine, as far as these tests need it: its sound output, but
/// not the copy of an unsaved pattern the user of this machine may have, which
/// would put a question in front of the window and must not be touched.
struct RealSound(NativeHost);

impl Host for RealSound {
    fn open_audio(&mut self, tempo: Tempo) -> Result<Box<dyn AudioOutput>, String> {
        self.0.open_audio(tempo)
    }
    fn pick_file(&mut self, request: FileRequest, suggestion: &Suggestion) -> Option<PathBuf> {
        self.0.pick_file(request, suggestion)
    }
    fn now(&self) -> Instant {
        self.0.now()
    }
    fn data_folder(&self) -> Option<PathBuf> {
        None
    }
    fn synthesise(
        &mut self,
        work: syzygy_document::sound_library::Synthesis,
    ) -> syzygy::background::Reply<syzygy_document::sound_library::Prepared> {
        self.0.synthesise(work)
    }

    fn spawn(&mut self, job: syzygy::background::Job) {
        self.0.spawn(job);
    }
}

/// An app without sound output, for the pictures.
fn silent() -> DrumApp {
    DrumApp::new(Box::new(FakeHost(fake::host([]))))
}

/// Keep providing UI passes while the worker runs. Start the musical
/// observation interval when the device has actually begun playing.
fn playing_window() -> Harness<'static, DrumApp> {
    let mut harness = Harness::builder()
        .with_size(OPENING_SIZE)
        .build_eframe(|cc| {
            let host = NativeHost {
                ctx: cc.egui_ctx.clone(),
                #[cfg(target_os = "macos")]
                _menu: None,
            };
            DrumApp::new(Box::new(RealSound(host)))
        });
    harness.step();
    harness.get_by_label("Play").click();
    let start = Instant::now();
    while harness.state().audio.transport() != Some(Transport::Playing) {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "playback did not start"
        );
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    harness
}

/// Presses Play against the real sound output and checks the UI follows.
///
/// Ignored because it needs an audio device and makes a short sound: run
/// it by hand with `cargo test -p syzygy -- --ignored real_output`.
#[test]
#[ignore = "needs an audio output device and is audible"]
fn plays_through_the_real_output() {
    let mut harness = playing_window();
    std::thread::sleep(std::time::Duration::from_millis(700));
    harness.step();
    harness.step();
    harness.get_by_label("Stop");
    harness.get_by_label_contains("Beat 2");
    let app = harness.state();
    assert!(app.audio.error().is_none());
    assert_eq!(app.audio.transport(), Some(Transport::Playing));
}

/// The most output latency accepted from the real output, for a built-in or
/// wired device. A Bluetooth output adds well over this, so it fails the test.
const MAX_OUTPUT_LATENCY: std::time::Duration = std::time::Duration::from_millis(20);

/// Plays for half a second and checks the output reports a small latency.
///
/// Ignored for the same reasons as [`plays_through_the_real_output`], and
/// meant for the built-in speakers or wired headphones.
#[test]
#[ignore = "needs an audio output device and is audible"]
fn reports_a_small_latency_through_the_real_output() {
    let harness = playing_window();
    let app = harness.state();
    assert!(app.audio.error().is_none(), "{:?}", app.audio.error());
    std::thread::sleep(std::time::Duration::from_millis(500));
    let latency = app.audio.output_info().and_then(|output| output.latency);
    println!("measured output latency: {latency:?} (limit {MAX_OUTPUT_LATENCY:?})");
    assert!(latency.is_some(), "the output reported no latency");
    assert!(
        latency.is_some_and(|latency| latency <= MAX_OUTPUT_LATENCY),
        "output latency {latency:?} is above {MAX_OUTPUT_LATENCY:?}"
    );
}

/// Draw the full eframe window. A widget harness adds an extra margin.
fn snapshot_window(
    app: DrumApp,
    theme: egui::Theme,
    size: egui::Vec2,
) -> Harness<'static, DrumApp> {
    let mut harness = Harness::builder()
        .with_size(size)
        .with_theme(theme)
        .with_context_setup(theme::install)
        .wgpu()
        .build_eframe(|_| app);
    harness.run();
    harness
}

/// Compare the window with `tests/snapshots/{name}.png`.
fn snapshot_of(app: DrumApp, theme: egui::Theme, size: egui::Vec2, name: &str) {
    snapshot_window(app, theme, size).snapshot(name);
}

/// An app in a busier state, to judge the design: a tuplet track, a track with
/// its own tempo, a muted and a soloed track, a boosted master equalizer, a quieter track with its own
/// equalizer, a status message and a notation error.
fn busy_app() -> DrumApp {
    let mut app = silent();
    if let Some(row) = app.model.rows.get_mut(1) {
        row.step = StepChoice::DEFAULT_TUPLET;
    }
    app.model.set_own_bpm(2, Some(Tempo::clamped(133)));
    app.model.master.set_eq(4, -3, 6);
    if let Some(row) = app.model.rows.get_mut(1) {
        row.strip = StripChoice::new(60, EqChoice::new(-4, 2, 5));
    }
    app.model.set_notation(3, "X.x?");
    // One row muted and one soloed, to see both states.
    if let Some(row) = app.model.rows.first_mut() {
        row.muted = true;
    }
    if let Some(row) = app.model.rows.get_mut(2) {
        row.solo = true;
    }
    app.tell(Ok("Saved groove.json".to_owned()));
    app
}

/// Renders the default window to `tests/snapshots/default_ui.png`.
///
/// Run `cargo test -p syzygy -- --ignored snapshot` to check the pictures.
/// Refresh the references on macOS with `UPDATE_SNAPSHOTS=force` to include
/// small colour differences even when they fall within the tolerance.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_default_ui() {
    snapshot_of(
        starter_at(None),
        egui::Theme::Dark,
        OPENING_SIZE,
        "default_ui",
    );
}

/// The light theme; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_light_ui() {
    snapshot_of(
        starter_at(None),
        egui::Theme::Light,
        OPENING_SIZE,
        "default_ui_light",
    );
}

/// Hold playback at the same place in the groove for every picture.
fn snapshot_playing(theme: egui::Theme, size: egui::Vec2, name: &str) {
    snapshot_of(starter_at(Some(1.3)), theme, size, name);
}

/// The playing window in the dark theme; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_while_playing() {
    snapshot_playing(egui::Theme::Dark, OPENING_SIZE, "playing_ui");
}

/// The playing window in the light theme; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_while_playing_light() {
    snapshot_playing(egui::Theme::Light, OPENING_SIZE, "playing_ui_light");
}

/// The narrowest window while the metronome counts in; see
/// [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_while_counting_in() {
    let output = fake::output();
    let mut state = output.borrow_mut();
    state.transport = Transport::CountingIn;
    (state.start, state.position) = (-4.0, -1.5);
    drop(state);
    let mut app = DrumApp::new(Box::new(FakeHost(fake::host([Ok(output)]))));
    app.settings.metronome.on = true;
    snapshot_of(
        app,
        egui::Theme::Dark,
        egui::vec2(820.0, 640.0),
        "counting_in_ui",
    );
}

/// The whole window while playing, tall enough to show every track and the
/// overview below them: the picture in the README. See
/// [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU"]
fn snapshot_of_the_whole_window_while_playing() {
    snapshot_playing(egui::Theme::Dark, egui::vec2(1000.0, 1250.0), "readme_ui");
}

/// A track with its equalizer section open, in the dark theme; see
/// [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_an_open_track_equalizer() -> Result<(), Box<dyn Error>> {
    let mut harness = snapshot_window(starter_at(None), egui::Theme::Dark, OPENING_SIZE);
    row_mut(&mut harness.state_mut().model, 1)?.strip =
        StripChoice::new(60, EqChoice::new(-4, 2, 5));
    harness.get_by_label("Track 2 equalizer").click();
    harness.run();
    harness.snapshot("open_equalizer_ui");
    Ok(())
}

/// A busier state in the dark theme; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_a_busy_ui() {
    let size = egui::vec2(1000.0, 640.0);
    snapshot_of(busy_app(), egui::Theme::Dark, size, "busy_ui");
}

/// A busier state in the light theme; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_a_busy_light_ui() {
    let size = egui::vec2(1000.0, 640.0);
    snapshot_of(busy_app(), egui::Theme::Light, size, "busy_ui_light");
}

/// One notice of each level, in the theme of this picture.
fn snapshot_of_notices(theme: egui::Theme, name: &str) {
    let mut app = silent();
    let now = app.host.now();
    let sounds = "could not read ride.wav: file not found; using a synthesised sound instead";
    app.notices
        .post(Topic::Sounds, Notice::warning(sounds), now);
    app.tell(Notice::info("Saved pattern.json"));
    snapshot_of(app, theme, egui::vec2(1000.0, 420.0), name);
}

/// The three levels of notices in the dark theme; see
/// [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_notices() {
    snapshot_of_notices(egui::Theme::Dark, "notices_ui");
}

/// The three levels of notices in the light theme; see
/// [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_light_notices() {
    snapshot_of_notices(egui::Theme::Light, "notices_ui_light");
}

/// The narrowest supported window; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_a_narrow_ui() {
    let size = egui::vec2(820.0, 640.0);
    snapshot_of(busy_app(), egui::Theme::Dark, size, "narrow_ui");
}

/// The narrowest window with the longest realignment text, which must wrap
/// without touching the file buttons; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_a_narrow_ui_with_a_long_realignment_text() {
    let mut app = silent();
    for (index, (len, bpm)) in [(7, 97), (11, 133), (13, 71), (5, 240)]
        .into_iter()
        .enumerate()
    {
        app.model.set_length(index, len);
        app.model.set_own_bpm(index, Some(Tempo::clamped(bpm)));
    }
    let size = egui::vec2(820.0, 640.0);
    snapshot_of(app, egui::Theme::Dark, size, "narrow_long_text_ui");
}

/// A wide window; see [`snapshot_of_the_default_ui`].
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_a_wide_ui() {
    let size = egui::vec2(1400.0, 640.0);
    snapshot_of(busy_app(), egui::Theme::Dark, size, "wide_ui");
}

/// A tall window with the overview at the bottom of it; see [`snapshot_of_the_default_ui`].
fn snapshot_of_the_overview_of(app: DrumApp, name: &str) {
    snapshot_of(app, egui::Theme::Dark, egui::vec2(1000.0, 960.0), name);
}

/// The two three-limb examples share an open hi-hat, snare and kick.
fn three_limbs(hat: &str, snare: &str, kick: &str) -> DrumApp {
    let mut app = silent();
    app.model = sixteenths(&[
        (Instrument::HiHat, hat),
        (Instrument::Snare, snare),
        (Instrument::Kick, kick),
    ]);
    app.model
        .set_sound(0, syzygy_document::model::SoundChoice::builtin(2));
    app
}

/// Three limbs of 5, 3 and 4 sixteenths, the hi-hat, the snare and the kick:
/// where they hit together, in the overview.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_overview_of_four_three_and_five() {
    snapshot_of_the_overview_of(
        three_limbs("X.xx.", "X..", "X..."),
        "overview_four_three_five",
    );
}

/// Sixteenths against triplets: steps of different widths in one picture.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_overview_of_sixteenths_against_triplets() -> Result<(), Box<dyn Error>> {
    let mut app = three_limbs("Xg.x.", "X.x", "X.xx");
    row_mut(&mut app.model, 0)?.step = StepChoice::Eighth;
    row_mut(&mut app.model, 1)?.step = StepChoice::EighthTriplet;
    snapshot_of_the_overview_of(app, "overview_mixed_steps");
    Ok(())
}

/// A track with its own tempo: the overview is not drawn and says why.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_overview_hidden_by_an_own_tempo() {
    let mut app = silent();
    app.model.set_own_bpm(1, Some(Tempo::clamped(133)));
    snapshot_of_the_overview_of(app, "overview_own_tempo");
}

/// A pattern that takes too many steps to draw: the overview says so.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_overview_of_a_pattern_that_is_too_long() {
    let mut app = silent();
    for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
        app.model.set_length(row, length);
    }
    snapshot_of_the_overview_of(app, "overview_too_long");
}

/// A snare in "3 over 4" against a kick in quarters: 28 beats in two lines of
/// 14, and a snare step that crosses the end of the first line. Its first
/// piece runs on to the edge with a square end, and its rest in the second
/// line is a thin bar, so it is not taken for a stroke of its own.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_the_overview_of_a_step_cut_at_the_end_of_a_line() -> Result<(), Box<dyn Error>> {
    let mut app = silent();
    app.model = super::ui_tests::model_from(super::ui_tests::THREE_OVER_FOUR)?;
    snapshot_of(
        app,
        egui::Theme::Dark,
        egui::vec2(1000.0, 960.0),
        "overview_three_over_four",
    );
    Ok(())
}

/// A track with an instrument that was made for it, and the section it is
/// changed in; see [`snapshot_of_the_default_ui`].
fn snapshot_making(theme: egui::Theme, name: &str) {
    let mut harness = snapshot_window(starter_at(None), theme, OPENING_SIZE);
    harness.get_by_label("Track 1 instrument").click();
    harness.run();
    harness.get_by_label("Make my own Ride…").click();
    harness.run();
    // One ride with bow, edge and bell. The editor shows the bell's MIDI note.
    for sound in ["Ride · Edge · Crash", "Ride · Bell · Ping"] {
        harness.get_by_label("Track 1 add from kit").click();
        harness.run();
        harness.get_by_label(sound).click();
        harness.run();
    }
    harness.snapshot(name);
}

/// The section that an instrument is made in, in the dark theme.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_making_an_instrument() {
    snapshot_making(egui::Theme::Dark, "instrument_ui");
}

/// The section that an instrument is made in, in the light theme.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_making_an_instrument_light() {
    snapshot_making(egui::Theme::Light, "instrument_ui_light");
}

/// A percentage beside BPM, a straight kick and two independent overrides.
#[test]
#[ignore = "needs a GPU and its pixels differ between machines"]
fn snapshot_of_swing_controls() -> Result<(), Box<dyn Error>> {
    use syzygy_engine::{Swing, SwingAmount};
    let mut model = syzygy_document::model::Model {
        swing: Swing::Sixteenth(SwingAmount::DEFAULT),
        ..Default::default()
    };
    row_mut(&mut model, 0)?.swing = Some(Swing::Eighth(SwingAmount::TRIPLET));
    row_mut(&mut model, 2)?.swing = Some(Swing::Sixteenth(SwingAmount::new(55).ok_or("swing")?));
    row_mut(&mut model, 3)?.swing = Some(Swing::Straight);
    let app = super::test_support::with_model(fake::host([Ok(fake::output())]), model);
    snapshot_of(app, egui::Theme::Dark, OPENING_SIZE, "swing");
    Ok(())
}
