//! Windows for behaviour tests. Startup and session tests use `DrumApp::new`
//! directly so they exercise the real first launch or restored document.

#[path = "../../tests/support/reader.rs"]
mod reader;

pub(super) use reader::{delayed_click, delayed_value};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use syzygy_audio::{SoundSet, Transport};
use syzygy_engine::Tempo;

use super::redraw::Activity;
use super::{DrumApp, Model, OverviewCache, SavePoint};
use crate::fake::{self, Call, FakeHost, SharedHost, SharedOutput};
use crate::menu::{Export, MenuAction};
use syzygy::notice::Topic;
use syzygy::theme;
use syzygy_document::arrangement::Snapshot;
use syzygy_document::fixtures::{four_tracks, row_mut};
use syzygy_document::model::{Position, SoundChoice};
use syzygy_document::volume::Volume;

impl DrumApp {
    /// Performs an action directly, without drawing a frame first.
    pub(super) fn perform(&mut self, action: MenuAction, ctx: &egui::Context, now: Instant) {
        let command = self.audio.transport().map(|state| self.audio.button(state));
        self.perform_shown(action, command, ctx, now);
    }
}

/// Quits `app` as the system does at the end: its process is gone, so the lock
/// on the recovery copy is free for the next launch.
pub(super) fn quit(app: &mut DrumApp) {
    eframe::App::on_exit(app);
    app.copy = syzygy_document::recovery::RecoveryCopy::default();
}

/// A first launch with a working output, stopped or playing at a fixed beat.
pub(super) fn starter_at(beat: Option<f64>) -> DrumApp {
    let output = fake::output();
    if let Some(position) = beat {
        let mut state = output.borrow_mut();
        state.transport = Transport::Playing;
        state.position = position;
    }
    DrumApp::new(Box::new(FakeHost(fake::host([Ok(output)]))))
}

/// Start with this untitled document, without recording an edit.
pub(super) fn with_model(host: SharedHost, model: Model) -> DrumApp {
    let mut app = DrumApp::new(Box::new(FakeHost(host)));
    app.save_point = SavePoint::Untitled(model.clone());
    app.history.reset(&model);
    app.overview = OverviewCache::of(&model);
    app.model = model;
    app
}

/// No sound output, with the notice explaining why.
pub(super) fn silent_with_host() -> (DrumApp, SharedHost) {
    let host = fake::host([]);
    (with_model(Rc::clone(&host), four_tracks()), host)
}

/// No sound output, and no notice about it.
pub(super) fn quiet_with_host() -> (DrumApp, SharedHost) {
    let (mut app, host) = silent_with_host();
    app.audio.dismiss_error();
    (app, host)
}

pub(super) fn quiet_for(model: Model) -> DrumApp {
    let mut app = with_model(fake::host([]), model);
    app.audio.dismiss_error();
    app
}

pub(super) fn quiet() -> DrumApp {
    quiet_with_host().0
}

/// A window with a sound output the test can inspect.
pub(super) fn with_sound() -> (DrumApp, SharedOutput, SharedHost) {
    with_sound_for(four_tracks())
}

/// A non-neutral strip makes a dropped volume change audible.
pub(super) fn with_quieter_ride() -> Result<(DrumApp, SharedOutput, SharedHost), &'static str> {
    let mut model = four_tracks();
    row_mut(&mut model, 0)?.strip.volume = Volume::clamped(80);
    Ok(with_sound_for(model))
}

pub(super) fn with_sound_for(model: Model) -> (DrumApp, SharedOutput, SharedHost) {
    let output = fake::output();
    output.borrow_mut().tempo = model.bpm;
    let host = fake::host([Ok(Rc::clone(&output))]);
    (with_model(Rc::clone(&host), model), output, host)
}

/// A playback position with every track at `beats`.
pub(super) fn steady(beats: f64) -> Position {
    Position::steady(beats)
}

pub(super) fn tempo(bpm: u16) -> Tempo {
    Tempo::clamped(bpm)
}

/// An app whose host has no sound output, as on a machine without a sound card.
pub(super) fn silent() -> DrumApp {
    silent_with_host().0
}

/// Chooses `format` as a menu would, answering the file dialog with `path`,
/// and lets an export that was started run to its end, as the other thread would.
pub(super) fn export(app: &mut DrumApp, host: &SharedHost, format: Export, path: &Path) {
    let ctx = egui::Context::default();
    host.borrow_mut().answers.push_back(path.to_owned());
    app.perform(MenuAction::Export(format), &ctx, Instant::now());
    fake::run_jobs(host);
    app.collect_export();
}

/// Pressing or letting go of the mouse button at `pos`.
pub(super) fn mouse_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Pressing the space bar.
pub(super) fn space_bar() -> egui::Event {
    key_down(egui::Key::Space)
}

/// A complete shortcut in one input pass. `Harness::key_press` would split it across frames.
pub(super) fn history_keys(modifiers: egui::Modifiers) -> [egui::Event; 2] {
    [true, false].map(|pressed| egui::Event::Key {
        key: egui::Key::Z,
        physical_key: Some(egui::Key::Z),
        pressed,
        repeat: false,
        modifiers,
    })
}

/// A press in this input pass, without queuing a release in another.
pub(super) fn key_down(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

impl DrumApp {
    /// Sends the current state when a test drives the model without a frame.
    pub(super) fn send_changes(&mut self) -> bool {
        self.send_wanted(&self.wanted()) == super::playback::Delivery::QueueFull
    }
}

pub(super) fn calls(output: &SharedOutput) -> Vec<Call> {
    output.borrow().calls.clone()
}

pub(super) fn harness() -> Harness<'static, DrumApp> {
    harness_for(quiet())
}

/// The opening window with the same size and style as the application.
pub(super) fn harness_for(app: DrumApp) -> Harness<'static, DrumApp> {
    Harness::builder()
        .with_size(crate::OPENING_SIZE)
        .with_context_setup(theme::install)
        .build_eframe(|_| app)
}

/// Whether the audio thread was given the arrangement the model asks for.
pub(super) fn has_arrangement(app: &DrumApp) -> bool {
    app.audio.has_arrangement(&Snapshot::of(&app.model))
}

/// What the user is told about the sound files of the tracks.
pub(super) fn sound_text(app: &DrumApp) -> Result<&str, &'static str> {
    app.notices
        .about(Topic::Sounds)
        .map(|notice| notice.text.as_str())
        .ok_or("nothing about the sounds")
}

pub(super) fn status_text(app: &DrumApp) -> Result<&str, &'static str> {
    app.shown()
        .map(|status| status.text.as_str())
        .ok_or("no status")
}

/// A short mono WAV file whose samples no built-in sound shares.
pub(super) fn write_wav(directory: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
    let path = directory.join(name);
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec)?;
    for sample in [0_i16, 12_000, -12_000, 6_000, 0] {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    Ok(path)
}

/// An export that a missing sound stopped, with the warning about that
/// sound already replaced by why nothing was exported.
pub(super) fn refused_export(
    directory: &Path,
    missing: PathBuf,
) -> Result<(DrumApp, SharedOutput, SharedHost), Box<dyn Error>> {
    let (mut app, output, host) = with_sound();
    app.send_changes();
    app.model.set_sound(0, SoundChoice::file(missing));
    export(&mut app, &host, Export::Wav, &directory.join("loop.wav"));
    assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
    Ok((app, output, host))
}

/// A change made to the model of a stopped window.
pub(super) type Change = fn(&mut DrumApp);

/// Writes another take over the file at `path`: longer than [`write_wav`]'s.
pub(super) fn replace_wav(path: &Path) -> Result<(), Box<dyn Error>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for sample in [3_000_i16; 40] {
        writer.write_sample(sample)?;
    }
    writer.finalize()?;
    Ok(())
}

/// Makes the file at `path` an hour old, so the sound library trusts how
/// it looks: a file written a moment ago is read again at the next check.
pub(super) fn age(path: &Path) -> Result<(), Box<dyn Error>> {
    let hour = Duration::from_secs(3600);
    let then = std::time::SystemTime::now() - hour;
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(then)?;
    Ok(())
}

/// The sound the first track gets at `rate` from a library that has read nothing yet.
pub(super) fn fresh_sound(path: &Path, rate: u32) -> Result<SoundSet, Box<dyn Error>> {
    let mut app = quiet();
    app.set_custom_sound(0, path.to_owned());
    let (arrangement, problems) = app.resolve_arrangement(&Snapshot::of(&app.model), rate);
    assert_eq!(problems, Vec::new());
    Ok(arrangement.sound(0).ok_or("no sound")?.clone())
}

pub(super) fn activity(transport: Transport, position: Option<&Position>) -> Activity<'_> {
    Activity {
        transport,
        awaiting_play: false,
        settling: false,
        searching: false,
        retrying: None,
        position,
        buffer: Duration::ZERO,
        look_again: None,
    }
}

/// A window whose app listens to a menu that sends through the returned sender.
pub(super) fn with_menu() -> (
    Harness<'static, DrumApp>,
    std::sync::mpsc::Sender<MenuAction>,
    SharedOutput,
    SharedHost,
) {
    let (app, output, host) = with_sound();
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut harness = harness_for(app.with_menu_events(receiver));
    harness.step();
    output.borrow_mut().calls.clear();
    (harness, sender, output, host)
}

// ---- files -------------------------------------------------------------

pub(super) fn answer(host: &SharedHost, path: PathBuf) {
    host.borrow_mut().answers.push_back(path);
}

/// The commands the last frame sent to the window.
pub(super) fn window_commands(harness: &Harness<'static, DrumApp>) -> Vec<egui::ViewportCommand> {
    harness
        .output()
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map_or_else(Vec::new, |output| output.commands.clone())
}

/// Whether the button called `label` is switched off.
pub(super) fn is_off(harness: &Harness<'static, DrumApp>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_disabled()
}

/// Has the list glide for so many `seconds` to where it is scrolled to. In the app
/// it glides for some frames; in a test it does not, unless told so, and what comes
/// in between is not seen. A frame of a test is a quarter of a second.
pub(super) fn glide(harness: &Harness<'static, DrumApp>, seconds: f32) {
    let glide = egui::style::ScrollAnimation::duration(seconds);
    harness
        .ctx
        .all_styles_mut(|style| style.scroll_animation = glide);
}
