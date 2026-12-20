//! The application: ties the editable [`Model`] to the sound output.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;
use syzygy_audio::{Arrangement, AudioError, MAX_TRACKS, Sound};
use syzygy_engine::{Beats, Pattern, Tempo};
use syzygy_export::{ExportError, export_span, midi_bytes, wav_bytes};

use crate::host::{AudioOutput, FileRequest, Host};
use crate::menu::{MenuAction, WEBSITE};
use crate::storage;
use crate::theme;
use crate::ui::{self, Status};
use syzygy::files::display_name;
use syzygy::model::{
    Model, Position, SoundChoice, StripChoice, latency_text, mixed_number, realignment_text,
    seconds_until_visible_change, unit,
};
use syzygy::sound_library::SoundLibrary;

/// The sample rate of exported WAV files, in frames per second.
const EXPORT_SAMPLE_RATE: u32 = 48_000;
/// The window is never drawn more often than this while playing: 60 frames a second.
///
/// Without a cap the window would redraw as fast as the machine allows
/// whenever the display does not pace it (hidden, covered or on another screen).
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// The longest the window waits between draws while playing, in case the next change is unknown.
const MAX_WAIT: Duration = Duration::from_millis(250);
/// After Play or Stop is pressed, the window keeps looking for this long for the audio
/// thread's answer, because it only picks the command up at its next buffer.
const SETTLE_TIME: Duration = Duration::from_millis(250);
/// After the sound device was lost, a new one is tried at most this often, so
/// a device that stays away cannot keep the program busy.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

/// The Syzygy window.
pub struct DrumApp {
    /// What the user is editing.
    model: Model,
    /// The real machine, or a fake one in tests.
    host: Box<dyn Host>,
    /// The sound output, or `None` when it could not be opened.
    output: Option<Box<dyn AudioOutput>>,
    /// Why there is no sound, or the last audio problem, for the banner.
    audio_error: Option<String>,
    /// When a new sound output was last tried after the old one was lost.
    last_reconnect: Option<Instant>,
    /// Ready-made sounds, shared between playback and export.
    library: SoundLibrary,
    /// The audio thread has not yet been given the latest pattern or sounds.
    arrangement_dirty: bool,
    /// The audio thread has not yet been given the latest tempo.
    tempo_dirty: bool,
    /// The audio thread has not yet been given the latest master volume and equalizer.
    master_dirty: bool,
    /// Per track: the audio thread has not yet been given its latest volume and
    /// equalizer. Only set by a change of the strip alone: a new arrangement
    /// carries every strip, so sending one clears these.
    strips_dirty: [bool; MAX_TRACKS],
    /// The result of the last open, save or export, for the top bar.
    status: Option<Status>,
    /// Until when the window keeps redrawing to see Play or Stop take effect.
    settle_until: Option<Instant>,
    /// Where the native menu bar sends what was chosen, if there is one.
    menu_events: Option<Receiver<MenuAction>>,
}

impl DrumApp {
    /// Builds the app and tries to open the sound output through `host`.
    ///
    /// When there is no sound output the window still works for editing and
    /// exporting, and says why.
    pub fn new(mut host: Box<dyn Host>) -> Self {
        let model = Model::default();
        let (output, audio_error) = match open_output(host.as_mut(), model.bpm) {
            Ok(output) => (Some(output), None),
            Err(error) => (None, Some(error)),
        };
        Self {
            model,
            host,
            output,
            audio_error,
            last_reconnect: None,
            library: SoundLibrary::new(),
            arrangement_dirty: true,
            tempo_dirty: true,
            master_dirty: true,
            strips_dirty: [false; MAX_TRACKS],
            status: None,
            settle_until: None,
            menu_events: None,
        }
    }

    /// Listens for what the native menu bar asks for.
    ///
    /// The sender is expected to wake the window after each send, since an idle
    /// window does not redraw by itself.
    #[must_use]
    pub fn with_menu_events(mut self, events: Receiver<MenuAction>) -> Self {
        self.menu_events = Some(events);
        self
    }

    /// Starts playback right away, as `--autoplay` asks.
    ///
    /// This exists so resource use while playing can be measured without
    /// anyone clicking Play.
    #[must_use]
    pub fn with_autoplay(mut self, autoplay: bool) -> Self {
        if autoplay {
            self.toggle_play();
        }
        self
    }

    /// Draws one frame and handles everything it triggers.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let now = self.host.now();
        self.reconnect_if_lost(now);
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ui.ctx().content_rect());
        let pattern_before = self.model.pattern();
        let sounds_before = sound_choices(&self.model);
        let bpm_before = self.model.bpm;
        let master_before = self.model.master;
        let strips_before = strips_of(&self.model);

        // A lost output still says "playing", so it is ignored until replaced.
        let lost = self.output_lost();
        let playing = !lost
            && self
                .output
                .as_ref()
                .is_some_and(|output| output.is_playing());
        let position = self.output.as_ref().filter(|_| !lost).map(|output| {
            let rendered = Position {
                beats: output.position_beats(),
                seconds: output.elapsed_seconds(),
            };
            // What is heard now was rendered one output latency ago.
            output.output_latency().map_or(rendered, |latency| {
                rendered.delayed(latency, self.model.bpm)
            })
        });
        let latency = latency_text(
            self.output
                .as_ref()
                .filter(|_| !lost)
                .and_then(|output| output.output_latency()),
        );

        let space_pressed = ui.input(|input| input.key_pressed(egui::Key::Space))
            && !ui.ctx().egui_wants_keyboard_input();
        let realignment = realignment_text(&pattern_before);
        let notice = self.audio_notice();
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            &mut self.model.master,
            position.filter(|_| playing).map(|position| position.beats),
            ui::Readouts {
                realignment: &realignment,
                latency: latency.as_deref(),
            },
            notice.as_deref(),
            self.status.as_ref(),
        );
        let wants_file = ui::track_list(ui, &mut self.model, position.filter(|_| playing));

        // The button, the Space key and the menu bar all end up in `perform`.
        let mut requests = Vec::new();
        if top_bar.play_clicked || space_pressed {
            requests.push(MenuAction::TogglePlay);
        }
        requests.extend(top_bar.file_action);
        if let Some(events) = &self.menu_events {
            requests.extend(events.try_iter());
        }
        for action in requests {
            self.perform(action, ui.ctx(), now);
        }
        if let Some(row) = wants_file {
            self.run_sound_dialog(row);
        }
        self.arrangement_dirty |=
            self.model.pattern() != pattern_before || sound_choices(&self.model) != sounds_before;
        self.tempo_dirty |= self.model.bpm != bpm_before;
        self.master_dirty |= self.model.master != master_before;
        self.mark_changed_strips(&strips_before);
        self.send_changes();

        self.schedule_repaint(ui.ctx(), now, playing, lost, position);
    }

    /// Whether the sound output reported that it is gone, such as unplugged headphones.
    fn output_lost(&self) -> bool {
        self.output
            .as_ref()
            .is_some_and(|output| output.has_failed())
    }

    /// The sentence for the banner at the top, if there is a problem with the sound.
    fn audio_notice(&self) -> Option<String> {
        if self.output_lost() {
            Some(
                "Audio device was lost. Trying to reconnect… You can still edit patterns."
                    .to_owned(),
            )
        } else {
            self.audio_error
                .as_ref()
                .map(|error| format!("No sound: {error}. You can still edit patterns."))
        }
    }

    /// If the sound output was lost, opens a new one, at most once per [`RECONNECT_INTERVAL`].
    ///
    /// The new output knows nothing yet, so everything is marked as not sent.
    /// It starts stopped: whoever was playing presses Play again. Until it
    /// works, the old output stays in place so the banner keeps saying why
    /// there is no sound.
    fn reconnect_if_lost(&mut self, now: Instant) {
        if !self.output_lost() {
            return;
        }
        let too_soon = self
            .last_reconnect
            .is_some_and(|last| now.saturating_duration_since(last) < RECONNECT_INTERVAL);
        if too_soon {
            return;
        }
        self.last_reconnect = Some(now);
        if let Ok(output) = open_output(self.host.as_mut(), self.model.bpm) {
            self.output = Some(output);
            self.audio_error = None;
            self.arrangement_dirty = true;
            self.tempo_dirty = true;
            self.master_dirty = true;
        }
    }

    /// Marks every track whose strip differs from the one in `before`.
    fn mark_changed_strips(&mut self, before: &[StripChoice]) {
        let rows = self.model.rows.iter().enumerate();
        for (index, row) in rows {
            if before.get(index) != Some(&row.strip)
                && let Some(dirty) = self.strips_dirty.get_mut(index)
            {
                *dirty = true;
            }
        }
    }

    /// Asks egui to draw the window again when it can look different, if ever.
    fn schedule_repaint(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        playing: bool,
        lost: bool,
        position: Option<Position>,
    ) {
        let settling = self.settle_until.is_some_and(|until| now < until);
        if !settling {
            self.settle_until = None;
        }
        if let Some(wait) = self.repaint_wait(playing, settling, lost, position) {
            ctx.request_repaint_after(wait);
        }
    }

    /// How long until the window must be drawn again, or `None` if it can wait for input.
    ///
    /// While playing that is when a playhead square or the beat readout moves
    /// on, but never sooner than [`FRAME_INTERVAL`] and never later than
    /// [`MAX_WAIT`]. While `settling` after Play or Stop it is every frame
    /// interval. While the sound device is `lost` the window looks again at
    /// the longest interval, to try a new one. Standing still, nothing is
    /// scheduled: input and file actions wake the window by themselves.
    fn repaint_wait(
        &self,
        playing: bool,
        settling: bool,
        lost: bool,
        position: Option<Position>,
    ) -> Option<Duration> {
        let wait = if playing {
            position
                .and_then(|position| {
                    seconds_until_visible_change(position, &self.model.rows, self.model.bpm)
                })
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .unwrap_or(MAX_WAIT)
        } else if settling {
            FRAME_INTERVAL
        } else if lost {
            MAX_WAIT
        } else {
            return None;
        };
        Some(wait.clamp(FRAME_INTERVAL, MAX_WAIT))
    }

    /// Does what a menu item, a button or a key press asked for.
    pub fn perform(&mut self, action: MenuAction, ctx: &egui::Context, now: Instant) {
        match action {
            MenuAction::TogglePlay => {
                self.toggle_play();
                self.settle_until = Some(now + SETTLE_TIME);
            }
            MenuAction::OpenWebsite => ctx.open_url(egui::OpenUrl::new_tab(WEBSITE)),
            MenuAction::Open => {
                self.with_picked_file(ctx, FileRequest::OpenPattern, Self::open_from);
            }
            MenuAction::SaveAs => {
                self.with_picked_file(ctx, FileRequest::SavePattern, Self::save_to);
            }
            MenuAction::ExportMidi => {
                self.with_picked_file(ctx, FileRequest::ExportMidi, Self::export_midi_to);
            }
            MenuAction::ExportWav => {
                self.with_picked_file(ctx, FileRequest::ExportWav, Self::export_wav_to);
            }
        }
    }

    /// Asks for a file with a native dialog and gives it to `work`.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in the
    /// `*_to` and `open_from` methods, which need no dialog.
    fn with_picked_file(
        &mut self,
        ctx: &egui::Context,
        request: FileRequest,
        work: fn(&mut Self, &Path),
    ) {
        if let Some(path) = self.host.pick_file(request) {
            work(self, &path);
        }
        // Show the new status and pattern straight away.
        ctx.request_repaint();
    }

    /// Asks for a WAV file with a native dialog and gives it to `row`.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in
    /// [`set_custom_sound`](Self::set_custom_sound), which needs no dialog.
    fn run_sound_dialog(&mut self, row: usize) {
        if let Some(path) = self.host.pick_file(FileRequest::LoadSound) {
            self.set_custom_sound(row, path);
        }
    }

    /// Makes `row` play the WAV file at `path`.
    ///
    /// The file is not read here: that happens when the arrangement is built,
    /// where a problem falls back to the built-in sound and shows in the status line.
    fn set_custom_sound(&mut self, row: usize, path: PathBuf) {
        // Picking a file again usually means it changed, so read it afresh.
        self.library.forget(&path);
        self.model.set_sound(row, SoundChoice::Custom(path));
        // The comparison in `show` would catch this too, but the dialog runs after it.
        self.arrangement_dirty = true;
    }

    /// Replaces the model with the pattern in the file at `path` and tells the status line.
    ///
    /// On failure the current model is left as it was.
    fn open_from(&mut self, path: &Path) {
        match storage::load(path) {
            Ok(model) => {
                self.model = model;
                // The comparison in `show` cannot see a replaced model, so say so explicitly.
                self.arrangement_dirty = true;
                self.tempo_dirty = true;
                self.master_dirty = true;
                self.set_status(Ok(format!("Opened {}", file_name(path))));
            }
            Err(error) => {
                self.set_status(Err(format!("Could not open {}: {error}", file_name(path))));
            }
        }
    }

    /// Writes the model to the file at `path` and tells the status line.
    fn save_to(&mut self, path: &Path) {
        let result = match storage::save(path, &self.model) {
            Ok(()) => Ok(format!("Saved {}", file_name(path))),
            Err(error) => Err(format!("Could not save {}: {error}", file_name(path))),
        };
        self.set_status(result);
    }

    /// Exports one realignment cycle as a MIDI file at `path` and tells the status line.
    fn export_midi_to(&mut self, path: &Path) {
        self.export_to(path, midi_bytes);
    }

    /// Exports one realignment cycle as a WAV file at `path` and tells the status line.
    ///
    /// The sounds are the ones the tracks play, made at the export's own sample rate.
    /// A sound that cannot be loaded stops the export, so a file is never
    /// written with a sound the user did not choose.
    fn export_wav_to(&mut self, path: &Path) {
        let master = self.model.master.to_settings();
        let (arrangement, problems) = self.resolve_arrangement(EXPORT_SAMPLE_RATE);
        if let Some(problem) = problems.first() {
            let text = format!("Could not export {}: {problem}", file_name(path));
            self.set_status(Err(text));
            return;
        }
        self.export_to(path, |_, tempo, span| {
            wav_bytes(&arrangement, tempo, span, EXPORT_SAMPLE_RATE, master)
        });
    }

    /// Renders the pattern with `render`, writes the bytes to `path` and tells the status line.
    fn export_to(
        &mut self,
        path: &Path,
        render: impl FnOnce(&Pattern, Tempo, Beats) -> Result<Vec<u8>, ExportError>,
    ) {
        let result = match self.try_export(path, render) {
            Ok(span) => Ok(format!(
                "Exported {} {} to {}",
                mixed_number(span),
                unit(span, "beat"),
                file_name(path)
            )),
            Err(error) => Err(format!("Could not export {}: {error}", file_name(path))),
        };
        self.set_status(result);
    }

    /// The fallible part of an export. Returns how many beats were written.
    fn try_export(
        &self,
        path: &Path,
        render: impl FnOnce(&Pattern, Tempo, Beats) -> Result<Vec<u8>, ExportError>,
    ) -> Result<Beats, Box<dyn Error>> {
        let pattern = self.model.pattern();
        let span = export_span(&pattern);
        let bytes = render(&pattern, Tempo::new(self.model.bpm)?, span)?;
        std::fs::write(path, bytes)?;
        Ok(span)
    }

    /// Shows the outcome of a file action: `Ok` text normally, `Err` text as a warning.
    fn set_status(&mut self, result: Result<String, String>) {
        self.status = Some(match result {
            Ok(text) => Status {
                text,
                is_error: false,
            },
            Err(text) => Status {
                text,
                is_error: true,
            },
        });
    }

    /// Starts playback, or stops it if it is running. Does nothing without sound.
    fn toggle_play(&mut self) {
        if self.output_lost() {
            return;
        }
        let Some(output) = self.output.as_mut() else {
            return;
        };
        let result = if output.is_playing() {
            output.stop()
        } else {
            output.play()
        };
        self.report(result);
    }

    /// The pattern with the sound of every track at `sample_rate`.
    ///
    /// A custom sound that cannot be loaded is replaced by the instrument's
    /// first built-in sound, so playback always works. Each such problem is
    /// also returned as a sentence.
    fn resolve_arrangement(&mut self, sample_rate: u32) -> (Arrangement, Vec<String>) {
        let mut problems = Vec::new();
        let bpm = self.model.bpm;
        // Each track is built together with its sound, so they cannot get out of step.
        let tracks: Vec<_> = self
            .model
            .rows
            .iter()
            .map(|row| {
                let sound: Sound =
                    self.library
                        .sound_for(row, sample_rate)
                        .unwrap_or_else(|problem| {
                            problems.push(problem);
                            self.library.builtin(row.instrument, 0, sample_rate)
                        });
                (row.to_track(bpm), sound)
            })
            .collect();
        // Sounds of tracks that were removed or changed are no longer needed.
        self.library.retain_used(&self.model.rows);
        let strips = self
            .model
            .rows
            .iter()
            .map(|row| row.strip.to_settings())
            .collect();
        // No step the model can make is shorter than 1/640 of a beat, well
        // above the audio's minimum, so this never falls back to silence.
        let arrangement = Arrangement::from_tracks(tracks)
            .unwrap_or_default()
            .with_strips(strips);
        // Tell the audio which tracks keep their own tempo, so a change of the
        // master tempo does not move them (the pattern holds their steps
        // converted for the current master tempo). Without a valid master
        // tempo there is nothing to convert for.
        let arrangement = match Tempo::new(bpm) {
            Ok(master) => arrangement.with_own_tempo_tracks(
                master,
                self.model
                    .rows
                    .iter()
                    .map(|row| row.own_bpm.and_then(|bpm| Tempo::new(bpm).ok()))
                    .collect(),
            ),
            Err(_) => arrangement,
        };
        (arrangement, problems)
    }

    /// Like [`resolve_arrangement`](Self::resolve_arrangement), and shows any
    /// sound problem in the status line.
    fn build_arrangement(&mut self, sample_rate: u32) -> Arrangement {
        let (arrangement, problems) = self.resolve_arrangement(sample_rate);
        if !problems.is_empty() {
            self.set_status(Err(format!(
                "{}; using the default sound instead",
                problems.join("; ")
            )));
        }
        arrangement
    }

    /// Gives the audio thread any pattern, sounds, tempo, volume or equalizer it has not seen yet.
    ///
    /// A flag is only cleared once the command was accepted, so a full queue
    /// just means trying again on the next frame. Nothing is sent to a lost
    /// output: its replacement gets everything.
    fn send_changes(&mut self) {
        if self.output_lost() {
            return;
        }
        // Taken out while sending: building the arrangement needs `self` as a whole.
        let Some(mut output) = self.output.take() else {
            return;
        };
        let arrangement = self
            .arrangement_dirty
            .then(|| self.build_arrangement(output.sample_rate()));
        let mut result = Ok(());
        if let Some(arrangement) = arrangement {
            result = output.set_arrangement(arrangement);
            self.arrangement_dirty = result.is_err();
            if result.is_ok() {
                // The new arrangement carries every track's strip.
                self.strips_dirty = [false; MAX_TRACKS];
            }
        }
        if self.tempo_dirty && result.is_ok() {
            // The tempo control keeps the value in range, so this only fails
            // for a value that cannot happen; there is nothing to send then.
            result = match Tempo::new(self.model.bpm) {
                Ok(tempo) => output.set_tempo(tempo),
                Err(_) => Ok(()),
            };
            self.tempo_dirty = result.is_err();
        }
        if self.master_dirty && result.is_ok() {
            result = output.set_master(self.model.master.to_settings());
            self.master_dirty = result.is_err();
        }
        if result.is_ok() {
            result = self.send_track_strips(output.as_mut());
        }
        self.output = Some(output);
        self.report(result);
    }

    /// Gives `output` the strip of every track that changed on its own.
    ///
    /// Stops at the first refusal and keeps that track marked, so a full
    /// queue just means trying again on the next frame.
    fn send_track_strips(&mut self, output: &mut dyn AudioOutput) -> Result<(), AudioError> {
        for (index, dirty) in self.strips_dirty.iter_mut().enumerate() {
            if !*dirty {
                continue;
            }
            // A track that is gone has nothing to send.
            if let Some(row) = self.model.rows.get(index) {
                output.set_track_strip(index, row.strip.to_settings())?;
            }
            *dirty = false;
        }
        Ok(())
    }

    /// Shows a real audio problem in the banner. A full queue is not one: it clears itself.
    fn report(&mut self, result: Result<(), AudioError>) {
        match result {
            Ok(()) | Err(AudioError::QueueFull) => {}
            Err(error) => self.audio_error = Some(error.to_string()),
        }
    }
}

/// Opens a sound output at the model's tempo, or says why that is not possible.
fn open_output(host: &mut dyn Host, bpm: u16) -> Result<Box<dyn AudioOutput>, String> {
    let tempo = Tempo::new(bpm).map_err(|error| error.to_string())?;
    host.open_audio(tempo)
}

/// Every row's strip, to notice when one changes.
fn strips_of(model: &Model) -> Vec<StripChoice> {
    model.rows.iter().map(|row| row.strip).collect()
}

/// Every row's sound choice, to notice when one changes.
fn sound_choices(model: &Model) -> Vec<SoundChoice> {
    model.rows.iter().map(|row| row.sound.clone()).collect()
}

/// The last part of a path, for messages. Falls back to the whole path.
fn file_name(path: &Path) -> String {
    display_name(path)
}

impl eframe::App for DrumApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod hardware_tests;

#[cfg(test)]
mod ui_tests;

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::rc::Rc;
    use std::sync::Arc;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use syzygy::model::StripChoice;
    use syzygy_audio::{EqSettings, StripSettings};
    use syzygy_engine::Instrument;

    use super::*;
    use crate::fake::{self, Call, FakeHost, Queue, SharedHost, SharedOutput};

    /// A playback position at the default tempo that never changed.
    fn steady(beats: f64) -> Position {
        Position::steady(beats, Model::default().bpm)
    }

    /// An app whose host has no sound output, as on a machine without a sound card.
    fn silent() -> DrumApp {
        DrumApp::new(Box::new(FakeHost(fake::host([]))))
    }

    /// Like [`silent`], without the banner that says why: for tests of the rest of the window.
    fn quiet() -> DrumApp {
        let mut app = silent();
        app.audio_error = None;
        app
    }

    /// An app with a fake sound output, which the test can look at and change.
    fn with_sound() -> (DrumApp, SharedOutput, SharedHost) {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
        (app, output, host)
    }

    fn calls(output: &SharedOutput) -> Vec<Call> {
        output.borrow().calls.clone()
    }

    fn harness() -> Harness<'static, DrumApp> {
        harness_for(quiet())
    }

    /// A 1000 by 560 window with the glass style, as the real window has it.
    fn harness_for(app: DrumApp) -> Harness<'static, DrumApp> {
        let harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app);
        theme::install(&harness.ctx);
        harness
    }

    #[test]
    fn shows_the_default_rows() {
        let harness = harness();
        // One step of each default row.
        harness.get_by_label("Kick step 1: accent");
        harness.get_by_label("Snare step 5: accent");
        harness.get_by_label("Hi-hat step 3: rest");
        harness.get_by_label("Ride bell step 5: rest");
        harness.get_by_label("Realigns every 30 beats (7½ bars of 4/4)");
    }

    #[test]
    fn clicking_a_step_changes_the_model() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness.get_by_label("Kick step 3: rest").click();
        harness.run();
        let kick = harness.state().model.rows.first().ok_or("no kick row")?;
        assert_eq!(kick.notation, "X.x.");
        harness.get_by_label("Kick step 3: stroke");
        Ok(())
    }

    #[test]
    fn right_clicking_a_step_clears_it() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness
            .get_by_label("Kick step 1: accent")
            .click_secondary();
        harness.run();
        let kick = harness.state().model.rows.first().ok_or("no kick row")?;
        assert_eq!(kick.notation, "....");
        Ok(())
    }

    #[test]
    fn own_tempo_starts_from_the_master_tempo() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness.get_by_label("Track 1 own tempo").click();
        harness.run();
        let kick = harness.state().model.rows.first().ok_or("no kick row")?;
        assert_eq!(kick.own_bpm, Some(100));
        harness.get_by_label("Track 1 own tempo BPM");
        Ok(())
    }

    #[test]
    fn every_track_has_a_sound_drop_down() {
        let harness = harness();
        harness.get_by_label("Track 1 sound");
        harness.get_by_label("Track 4 sound");
    }

    #[test]
    fn choosing_a_builtin_sound_changes_the_model_and_marks_it_dirty() -> Result<(), Box<dyn Error>>
    {
        let mut harness = harness();
        harness.run();
        harness.state_mut().arrangement_dirty = false;
        harness.get_by_label("Track 1 sound").click();
        harness.run();
        harness.get_by_label("Punchy").click();
        harness.run();
        let kick = harness.state().model.rows.first().ok_or("no kick row")?;
        assert_eq!(kick.sound, SoundChoice::Builtin(1));
        assert!(harness.state().arrangement_dirty);
        Ok(())
    }

    #[test]
    fn the_master_controls_exist() {
        let harness = harness();
        harness.get_by_label("Master volume");
        harness.get_by_label("Master equalizer low");
        harness.get_by_label("Master equalizer mid");
        harness.get_by_label("Master equalizer high");
        harness.get_by_label("Reset master equalizer");
    }

    #[test]
    fn changing_the_master_in_the_window_marks_it_dirty() {
        let mut harness = harness();
        harness.state_mut().model.master.set_eq(3, 0, -3);
        harness.run();
        harness.state_mut().master_dirty = false;
        harness.run();
        assert!(!harness.state().master_dirty);
        // The Reset button is a change made through the window.
        harness.get_by_label("Reset master equalizer").click();
        harness.run();
        assert!(harness.state().master_dirty);
    }

    #[test]
    fn the_reset_button_makes_the_master_equalizer_flat() {
        let mut harness = harness();
        harness.state_mut().model.master.set_eq(3, 0, -3);
        harness.run();
        harness.get_by_label("Reset master equalizer").click();
        harness.run();
        assert!(harness.state().model.master.eq.is_flat());
        assert!(harness.state().master_dirty);
    }

    #[test]
    fn add_track_adds_a_row() {
        // Tall enough that the button below the rows is on screen.
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 900.0))
            .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), quiet());
        theme::install(&harness.ctx);
        harness.run();
        harness.get_by_label("Add track").click();
        harness.run();
        assert_eq!(harness.state().model.rows.len(), 5);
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

    #[test]
    fn the_file_buttons_exist() {
        let harness = harness();
        harness.get_by_label("Open…");
        harness.get_by_label("Save as…");
        harness.get_by_label("Export MIDI…");
        harness.get_by_label("Export WAV…");
    }

    /// A way to call one of the export methods.
    type Export = fn(&mut DrumApp, &Path);

    fn status_text(app: &DrumApp) -> Result<&str, &'static str> {
        app.status
            .as_ref()
            .map(|status| status.text.as_str())
            .ok_or("no status")
    }

    #[test]
    fn save_then_open_restores_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pattern.json");
        let mut saver = quiet();
        saver.model.cycle_step(0, 1);
        saver.model.set_own_bpm(1, Some(133));
        saver.model.bpm = 87;
        saver.save_to(&path);
        assert_eq!(status_text(&saver)?, "Saved pattern.json");

        let mut opener = quiet();
        opener.arrangement_dirty = false;
        opener.tempo_dirty = false;
        opener.open_from(&path);
        assert_eq!(opener.model, saver.model);
        assert!(opener.arrangement_dirty && opener.tempo_dirty && opener.master_dirty);
        assert_eq!(status_text(&opener)?, "Opened pattern.json");
        assert_eq!(opener.status.as_ref().map(|s| s.is_error), Some(false));
        Ok(())
    }

    #[test]
    fn opening_a_missing_file_keeps_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        app.arrangement_dirty = false;
        app.tempo_dirty = false;
        app.open_from(&directory.path().join("missing.json"));
        assert_eq!(app.model, Model::default());
        assert!(!app.arrangement_dirty && !app.tempo_dirty);
        assert!(status_text(&app)?.starts_with("Could not open missing.json"));
        assert_eq!(app.status.as_ref().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn exporting_midi_writes_a_midi_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.mid");
        let mut app = quiet();
        app.export_midi_to(&path);
        assert!(std::fs::read(&path)?.starts_with(b"MThd"));
        assert_eq!(status_text(&app)?, "Exported 30 beats to groove.mid");
        Ok(())
    }

    #[test]
    fn exporting_wav_writes_a_wav_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let mut app = quiet();
        app.export_wav_to(&path);
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert_eq!(status_text(&app)?, "Exported 30 beats to groove.wav");
        Ok(())
    }

    #[test]
    fn exporting_wav_applies_the_master_and_track_strips() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let flat = directory.path().join("flat.wav");
        let boosted = directory.path().join("boosted.wav");
        let mut app = quiet();
        app.export_wav_to(&flat);
        app.model.master.set_eq(12, -12, 12);
        app.export_wav_to(&boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // Back to flat gives the first file again.
        app.model.master.reset_eq();
        app.export_wav_to(&boosted);
        assert_eq!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // So do a master volume and a track's volume.
        app.model.master.volume = 50;
        app.export_wav_to(&boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        app.model.master.volume = 100;
        app.model.rows.first_mut().ok_or("no row")?.strip.volume = 50;
        app.export_wav_to(&boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        app.model.rows.first_mut().ok_or("no row")?.strip.reset_eq();
        app.model.rows.first_mut().ok_or("no row")?.strip.eq.low = 12;
        app.model.rows.first_mut().ok_or("no row")?.strip.volume = 100;
        app.export_wav_to(&boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        Ok(())
    }

    #[test]
    fn exporting_an_empty_pattern_is_an_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        app.model.rows.clear();
        let exports: [(&str, Export); 2] = [
            ("empty.mid", DrumApp::export_midi_to),
            ("empty.wav", DrumApp::export_wav_to),
        ];
        for (name, export) in exports {
            let path = directory.path().join(name);
            export(&mut app, &path);
            assert!(!path.exists());
            assert!(status_text(&app)?.starts_with("Could not export"));
            assert_eq!(app.status.as_ref().map(|s| s.is_error), Some(true));
        }
        Ok(())
    }

    /// A short mono WAV file whose samples no built-in sound shares.
    fn write_wav(directory: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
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

    #[test]
    fn a_custom_wav_replaces_the_builtin_sound_of_its_track() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let mut app = quiet();
        let (before, problems) = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(problems, Vec::<String>::new());

        app.arrangement_dirty = false;
        app.set_custom_sound(0, path.clone());
        assert!(app.arrangement_dirty);
        assert_eq!(
            app.model.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::Custom(path))
        );
        let (after, problems) = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(after.sounds().len(), 4);
        let first = after.sound(0).ok_or("no sound")?;
        assert_eq!(first.len(), 5);
        assert_ne!(Some(first), before.sound(0));
        // The other tracks keep their sounds, and keep the same buffers.
        for track in 1..4 {
            let (old, new) = (before.sound(track), after.sound(track));
            assert!(old.zip(new).is_some_and(|(a, b)| Arc::ptr_eq(a, b)));
        }
        Ok(())
    }

    /// The cache used to keep every WAV ever used (about 2 MB each) until the
    /// program ended; now a sound nobody uses is let go at the next rebuild.
    #[test]
    fn sounds_that_no_track_uses_any_more_are_dropped_from_the_cache() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let first = write_wav(directory.path(), "one.wav")?;
        let second = write_wav(directory.path(), "two.wav")?;
        let mut app = quiet();
        app.set_custom_sound(0, first);
        app.set_custom_sound(1, second.clone());
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(app.library.cached_files(), 2);

        // Track 1 goes back to a built-in sound: its file is not needed.
        app.model.set_sound(1, SoundChoice::Builtin(0));
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(app.library.cached_files(), 1);

        // Replacing the whole model (as opening a file does) frees the rest.
        app.model = Model::default();
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(app.library.cached_files(), 0);
        // A file that is used again is simply read again.
        app.set_custom_sound(0, second);
        let (arrangement, problems) = app.resolve_arrangement(EXPORT_SAMPLE_RATE);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(arrangement.sound(0).map(|sound| sound.len()), Some(5));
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
            app.model.bpm = 100;
            app.model.set_own_bpm(0, Some(120));
            let mut sequencer = Sequencer::new(RATE, Tempo::new(100)?);
            let _ = sequencer.set_arrangement(app.resolve_arrangement(RATE).0);
            sequencer.play();
            let mut out = Vec::new();
            let mut done = 0;
            for &(frame, bpm) in changes.iter().chain(&[(24_000, 100)]) {
                let mut block = vec![0.0; frame - done];
                sequencer.render(&mut block);
                out.extend(block);
                done = frame;
                // What `send_changes` does when the tempo box changes.
                app.model.bpm = bpm;
                let _ = sequencer.set_arrangement(app.resolve_arrangement(RATE).0);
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
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        let arrangement = app.build_arrangement(EXPORT_SAMPLE_RATE);
        // Playback still works, with the instrument's first built-in sound.
        let expected = app.library.builtin(Instrument::Kick, 0, EXPORT_SAMPLE_RATE);
        assert!(Arc::ptr_eq(
            arrangement.sound(0).ok_or("no sound")?,
            &expected
        ));
        assert_eq!(arrangement.sounds().len(), 4);
        assert!(status_text(&app)?.starts_with("could not read gone.wav"));
        assert_eq!(app.status.as_ref().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn exporting_wav_with_a_custom_sound_works() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "hit.wav")?;
        let path = directory.path().join("groove.wav");
        let mut app = quiet();
        app.set_custom_sound(0, sound);
        app.export_wav_to(&path);
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert_eq!(status_text(&app)?, "Exported 30 beats to groove.wav");
        Ok(())
    }

    #[test]
    fn exporting_wav_with_a_missing_custom_sound_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let mut app = quiet();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        app.export_wav_to(&path);
        assert!(!path.exists());
        assert!(
            status_text(&app)?.starts_with("Could not export groove.wav: could not read gone.wav")
        );
        assert_eq!(app.status.as_ref().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn nothing_is_drawn_while_standing_still() {
        let app = quiet();
        assert_eq!(app.repaint_wait(false, false, false, None), None);
    }

    #[test]
    fn playing_waits_for_the_next_visible_change() {
        let app = quiet();
        // Default pattern at 100 bpm: sixteenths of 150 ms.
        assert_eq!(
            app.repaint_wait(true, false, false, Some(steady(0.0))),
            Some(Duration::from_millis(150))
        );
    }

    #[test]
    fn playing_never_draws_faster_than_the_frame_interval() {
        let app = quiet();
        // A hair before a step: the wait would be microseconds, but is capped.
        assert_eq!(
            app.repaint_wait(true, false, false, Some(steady(0.249_999))),
            Some(FRAME_INTERVAL)
        );
        assert_eq!(
            app.repaint_wait(false, true, false, None),
            Some(FRAME_INTERVAL),
            "settling after Play or Stop draws at the frame interval too"
        );
    }

    #[test]
    fn playing_without_a_known_position_still_polls() {
        let app = quiet();
        assert_eq!(app.repaint_wait(true, false, false, None), Some(MAX_WAIT));
        assert_eq!(
            app.repaint_wait(true, false, false, Some(steady(f64::NAN))),
            Some(MAX_WAIT)
        );
    }

    // ---- the sound output --------------------------------------------------

    #[test]
    fn the_app_opens_the_sound_output_at_the_default_tempo() {
        let (app, _output, host) = with_sound();
        assert_eq!(host.borrow().open_attempts, vec![Model::default().bpm]);
        assert!(app.output.is_some());
        assert!(app.audio_error.is_none());
        assert!(app.audio_notice().is_none());
    }

    #[test]
    fn without_a_sound_output_the_window_says_why() {
        let app = silent();
        assert!(app.output.is_none());
        assert_eq!(
            app.audio_notice().as_deref(),
            Some("No sound: no audio output device available. You can still edit patterns.")
        );
    }

    #[test]
    fn a_tempo_the_engine_rejects_is_reported_instead_of_opening() {
        let host = fake::host([]);
        let mut fake_host = FakeHost(Rc::clone(&host));
        assert!(open_output(&mut fake_host, 0).is_err());
        // The host was never asked.
        assert_eq!(host.borrow().open_attempts.len(), 0);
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
        let kick = arrangement.sound(0).ok_or("no sound")?;
        assert_eq!(
            kick.len(),
            syzygy_audio::synthesise(Instrument::Kick, 0, 44_100).len()
        );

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

        // A tempo change sends the tempo and nothing else. (The model is changed
        // directly here, as opening a file does, so the flag is set by hand.)
        harness.state_mut().model.bpm = 133;
        harness.state_mut().tempo_dirty = true;
        harness.step();
        assert_eq!(calls(&output), vec![Call::Tempo(133)]);
        output.borrow_mut().calls.clear();

        // A pattern change sends the pattern, built for the new tempo.
        harness.get_by_label("Kick step 3: rest").click();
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
        harness.state_mut().master_dirty = true;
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
    fn a_strip_change_sends_only_that_strip_not_an_arrangement() {
        let (app, output, _host) = with_sound();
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
        assert!(harness.state().strips_dirty.iter().all(|dirty| !dirty));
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
        let shaped = StripSettings::new(1.0, EqSettings::new(0.0, 0.0, -4.0));
        assert_eq!(calls(&output), vec![Call::TrackStrip(0, shaped)]);
    }

    #[test]
    fn a_new_arrangement_carries_every_strip_and_clears_the_pending_ones()
    -> Result<(), Box<dyn Error>> {
        let (mut app, output, _host) = with_sound();
        app.model.rows.get_mut(2).ok_or("no row")?.strip =
            StripChoice::new(60, syzygy::model::EqChoice::new(1, 2, 3));
        let expected = StripSettings::new(0.36, EqSettings::new(1.0, 2.0, 3.0));
        app.mark_changed_strips(&[]);
        assert!(app.strips_dirty.iter().any(|dirty| *dirty));
        app.send_changes();
        let sent = calls(&output);
        let arrangement = sent
            .first()
            .and_then(Call::arrangement)
            .ok_or("no arrangement")?;
        assert_eq!(arrangement.strip(2), expected);
        assert_eq!(arrangement.strip(0), StripSettings::NEUTRAL);
        // The arrangement made the separate strip command unnecessary.
        assert!(
            sent.iter()
                .all(|call| !matches!(call, Call::TrackStrip(..)))
        );
        assert!(app.strips_dirty.iter().all(|dirty| !dirty));
        Ok(())
    }

    #[test]
    fn a_strip_of_a_track_that_is_gone_is_dropped_and_a_refusal_is_retried()
    -> Result<(), Box<dyn Error>> {
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        // A pending strip for a track that no longer exists sends nothing.
        *app.strips_dirty.get_mut(10).ok_or("no slot")? = true;
        app.send_changes();
        assert_eq!(calls(&output).len(), 0);
        assert!(app.strips_dirty.iter().all(|dirty| !dirty));

        // A full queue keeps the strip pending for the next frame.
        app.model.rows.first_mut().ok_or("no row")?.strip.volume = 10;
        *app.strips_dirty.get_mut(0).ok_or("no slot")? = true;
        output.borrow_mut().queue = Queue::Full(1);
        app.send_changes();
        assert!(app.strips_dirty.first().copied().unwrap_or(false));
        app.send_changes();
        assert_eq!(calls(&output).len(), 1);
        assert!(app.strips_dirty.iter().all(|dirty| !dirty));
        Ok(())
    }

    #[test]
    fn a_full_queue_is_retried_on_the_next_frame() {
        let (mut app, output, _host) = with_sound();
        // The audio thread is behind for the first command.
        output.borrow_mut().queue = Queue::Full(1);
        app.send_changes();
        assert_eq!(calls(&output).len(), 0);
        assert!(app.arrangement_dirty);
        // Not an error the user needs to see.
        assert!(app.audio_error.is_none());
        app.send_changes();
        let sent = calls(&output);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(!app.arrangement_dirty);
    }

    #[test]
    fn a_refused_tempo_or_equalizer_does_not_lose_the_arrangement() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        harness.state_mut().model.bpm = 90;
        harness.state_mut().tempo_dirty = true;
        output.borrow_mut().queue = Queue::Full(1);
        harness.step();
        assert!(harness.state().tempo_dirty);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Tempo(90)]);
        output.borrow_mut().calls.clear();

        harness.state_mut().model.master.set_eq(1, 1, 1);
        harness.state_mut().master_dirty = true;
        output.borrow_mut().queue = Queue::Full(1);
        harness.step();
        assert!(harness.state().master_dirty);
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
    fn a_tempo_that_cannot_exist_is_never_sent() {
        // The tempo control keeps the value in range, so this is set by hand.
        let (mut app, output, _host) = with_sound();
        app.model.bpm = 0;
        app.send_changes();
        let sent = calls(&output);
        assert!(
            sent.iter().all(|call| !matches!(call, Call::Tempo(_))),
            "{sent:?}"
        );
        // It is not kept as pending either.
        assert!(!app.tempo_dirty);
        // The arrangement and the equalizer still went through.
        assert_eq!(sent.len(), 2);
    }

    #[test]
    fn a_real_audio_error_shows_in_the_banner() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        output.borrow_mut().queue = Queue::Broken;
        harness.state_mut().arrangement_dirty = true;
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
        output.borrow_mut().playing = true;
        harness.step();
        harness.get_by_label("Stop").click();
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
    }

    /// A window whose app listens to a menu that sends through the returned sender.
    fn with_menu() -> (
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

    #[test]
    fn a_menu_choice_plays_and_stops_like_the_button() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, output, _host) = with_menu();
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        output.borrow_mut().playing = true;
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
        Ok(())
    }

    #[test]
    fn menu_choices_ask_for_the_same_files_as_the_buttons() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, _output, host) = with_menu();
        for action in [
            MenuAction::SaveAs,
            MenuAction::Open,
            MenuAction::ExportMidi,
            MenuAction::ExportWav,
        ] {
            menu.send(action)?;
        }
        harness.step();
        assert_eq!(
            host.borrow().asked,
            vec![
                FileRequest::SavePattern,
                FileRequest::OpenPattern,
                FileRequest::ExportMidi,
                FileRequest::ExportWav
            ]
        );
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
    fn the_help_item_opens_the_project_page_in_a_browser() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, _output, _host) = with_menu();
        menu.send(MenuAction::OpenWebsite)?;
        harness.step();
        let opened = harness.output().platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == WEBSITE),
        );
        assert!(opened);
        Ok(())
    }

    #[test]
    fn a_menu_without_events_leaves_the_window_alone() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        assert!(calls(&output).iter().all(|call| *call != Call::Play));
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

    #[test]
    fn a_full_queue_makes_play_do_nothing_and_say_nothing() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();
        output.borrow_mut().queue = Queue::Full(1);
        harness.get_by_label("Play").click();
        harness.step();
        assert_eq!(calls(&output).len(), 0);
        assert!(harness.state().audio_error.is_none());
    }

    #[test]
    fn play_after_autoplay_flag() {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let app = DrumApp::new(Box::new(FakeHost(host))).with_autoplay(true);
        assert_eq!(calls(&output), vec![Call::Play]);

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
            state.playing = true;
            state.position = 5.3;
            state.elapsed = 3.18;
        }
        harness.step();
        harness.get_by_label("Stop");
        harness.get_by_label_contains("Beat 6");
        // Stopped again: the readout goes away.
        output.borrow_mut().playing = false;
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
            state.playing = true;
            state.position = 5.3;
            state.elapsed = 3.18;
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
    fn pressing_play_keeps_the_window_looking_for_a_quarter_second() {
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        assert!(harness.state().settle_until.is_none());

        harness.get_by_label("Play").click();
        harness.step();
        assert!(harness.state().settle_until.is_some());

        // Still settling after 100 ms, over after 300 ms.
        fake::advance(&host, Duration::from_millis(100));
        harness.step();
        assert!(harness.state().settle_until.is_some());
        fake::advance(&host, Duration::from_millis(200));
        harness.step();
        assert!(harness.state().settle_until.is_none());
    }

    #[test]
    fn a_lost_device_is_still_polled_for_but_standing_still_is_not() {
        let app = silent();
        assert_eq!(app.repaint_wait(false, false, true, None), Some(MAX_WAIT));
        assert_eq!(app.repaint_wait(false, false, false, None), None);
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
            state.playing = true;
            state.failed = true;
        }
        host.borrow_mut().outputs.extend(spares);
        (harness, output, host)
    }

    #[test]
    fn a_lost_device_shows_a_warning_and_stops_pretending_to_play() {
        let (mut harness, output, _host) = lost_device(vec![]);
        harness.step();
        harness.get_by_label_contains("Audio device was lost");
        // The dead output still says it is playing; the window does not believe it.
        harness.get_by_label("Play");
        assert!(harness.query_by_label_contains("Beat").is_none());

        // Neither Play nor edits are sent into the dead output.
        let before = calls(&output).len();
        harness.get_by_label("Play").click();
        harness.step();
        harness.state_mut().model.bpm = 150;
        harness.step();
        assert_eq!(calls(&output).len(), before);
    }

    #[test]
    fn a_lost_device_is_replaced_and_gets_everything_again() {
        let fresh = fake::output();
        let (mut harness, _old, host) = lost_device(vec![Ok(Rc::clone(&fresh))]);
        harness.state_mut().model.bpm = 133;
        harness.step();
        assert_eq!(host.borrow().open_attempts, vec![100, 133]);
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
        assert_eq!(sent.get(1), Some(&Call::Tempo(133)));
        assert!(matches!(sent.get(2), Some(Call::Master(_))));
        assert!(harness.state().audio_error.is_none());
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
    fn an_impossible_tempo_does_not_try_to_reconnect() {
        let (mut harness, _old, host) = lost_device(vec![]);
        harness.state_mut().model.bpm = 0;
        harness.step();
        // `open_output` refused before asking the host.
        assert_eq!(host.borrow().open_attempts.len(), 1);
        harness.get_by_label_contains("Audio device was lost");
    }

    // ---- files -------------------------------------------------------------

    fn answer(host: &SharedHost, path: PathBuf) {
        host.borrow_mut().answers.push_back(path);
    }

    #[test]
    fn the_file_buttons_ask_for_the_right_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();

        let save = directory.path().join("kept.json");
        answer(&host, save.clone());
        harness.get_by_label("Save as…").click();
        harness.run();
        assert!(save.exists());
        harness.get_by_label("Saved kept.json");

        // Changing the model and opening the saved file brings the old one back.
        harness.state_mut().model.cycle_step(0, 1);
        answer(&host, save);
        harness.get_by_label("Open…").click();
        harness.run();
        assert_eq!(harness.state().model, Model::default());
        harness.get_by_label("Opened kept.json");

        let midi = directory.path().join("beat.mid");
        answer(&host, midi.clone());
        harness.get_by_label("Export MIDI…").click();
        harness.run();
        assert!(std::fs::read(&midi)?.starts_with(b"MThd"));

        let wav = directory.path().join("beat.wav");
        answer(&host, wav.clone());
        harness.get_by_label("Export WAV…").click();
        harness.run();
        assert!(std::fs::read(&wav)?.starts_with(b"RIFF"));

        assert_eq!(
            host.borrow().asked,
            vec![
                FileRequest::SavePattern,
                FileRequest::OpenPattern,
                FileRequest::ExportMidi,
                FileRequest::ExportWav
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
        assert!(harness.state().status.is_none());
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
        harness.get_by_label("Track 2 sound").click();
        harness.run();
        harness.get_by_label("Load WAV…").click();
        harness.run();
        assert_eq!(calls(&output).len(), 0);
        assert_eq!(
            harness
                .state()
                .model
                .rows
                .get(1)
                .map(|row| row.sound.clone()),
            Some(SoundChoice::Builtin(0))
        );

        // Then a file: the track plays it, and the new sounds are sent.
        answer(&host, sound.clone());
        harness.get_by_label("Track 2 sound").click();
        harness.run();
        harness.get_by_label("Load WAV…").click();
        harness.run();
        harness.run();
        assert_eq!(
            harness
                .state()
                .model
                .rows
                .get(1)
                .map(|row| row.sound.clone()),
            Some(SoundChoice::Custom(sound))
        );
        let sent = calls(&output);
        assert_eq!(sent.len(), 1);
        harness.get_by_label("Track 2 sound");
        assert_eq!(host.borrow().asked, vec![FileRequest::LoadSound; 2]);
        Ok(())
    }

    #[test]
    fn a_pattern_the_exporter_refuses_shows_the_reason() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("never.mid");
        let mut app = silent();
        app.export_to(&path, |_, _, _| Err(ExportError::TooLong));
        assert!(!path.exists());
        assert_eq!(
            status_text(&app)?,
            "Could not export never.mid: the pattern is too long or too dense to export"
        );
        Ok(())
    }

    #[test]
    fn a_tempo_that_cannot_exist_stops_an_export_with_a_message() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("never.mid");
        let mut app = silent();
        app.model.bpm = 0;
        app.export_midi_to(&path);
        assert!(!path.exists());
        assert!(status_text(&app)?.starts_with("Could not export never.mid"));
        Ok(())
    }

    #[test]
    fn saving_to_an_unwritable_place_is_an_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = silent();
        // A directory cannot be written as a file.
        app.save_to(directory.path());
        assert!(status_text(&app)?.starts_with("Could not save"));
        assert_eq!(app.status.as_ref().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn a_bpm_the_engine_rejects_does_not_break_the_arrangement() {
        let mut app = silent();
        app.model.bpm = 0;
        let (arrangement, problems) = app.resolve_arrangement(48_000);
        assert_eq!(problems.len(), 0);
        assert_eq!(arrangement.sounds().len(), 4);
    }
}
