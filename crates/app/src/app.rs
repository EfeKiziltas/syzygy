//! The application: ties the editable [`Model`] to the audio [`Player`].

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use drumapp_audio::{Arrangement, AudioError, Player, Sound};
use drumapp_engine::{Beats, Pattern, Tempo};
use drumapp_export::{ExportError, export_span, midi_bytes, wav_bytes};
use eframe::egui;
use rfd::FileDialog;

use crate::storage;
use crate::theme;
use crate::ui::{self, FileAction, Status};
use drumapp::files::display_name;
use drumapp::model::{
    Model, Position, SoundChoice, mixed_number, realignment_text, seconds_until_visible_change,
    unit,
};
use drumapp::sound_library::SoundLibrary;

/// The sample rate of exported WAV files, in frames per second.
const EXPORT_SAMPLE_RATE: u32 = 48_000;
/// The rate sounds are made at when there is no audio device, so the arrangement can still be built.
const FALLBACK_SAMPLE_RATE: u32 = 48_000;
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

/// The drumapp window.
pub struct DrumApp {
    /// What the user is editing.
    model: Model,
    /// The sound output, or `None` when it could not be opened.
    player: Option<Player>,
    /// Why there is no sound, or the last audio problem, for the banner.
    audio_error: Option<String>,
    /// Ready-made sounds, shared between playback and export.
    library: SoundLibrary,
    /// The audio thread has not yet been given the latest pattern or sounds.
    arrangement_dirty: bool,
    /// The audio thread has not yet been given the latest tempo.
    tempo_dirty: bool,
    /// The audio thread has not yet been given the latest equalizer settings.
    eq_dirty: bool,
    /// The result of the last open, save or export, for the top bar.
    status: Option<Status>,
    /// Until when the window keeps redrawing to see Play or Stop take effect.
    settle_until: Option<Instant>,
}

impl DrumApp {
    /// Builds the app. Pass `None` for `player` to run without sound, as the tests do.
    pub fn new(player: Option<Player>, audio_error: Option<String>) -> Self {
        Self {
            model: Model::default(),
            player,
            audio_error,
            library: SoundLibrary::new(),
            arrangement_dirty: true,
            tempo_dirty: true,
            eq_dirty: true,
            status: None,
            settle_until: None,
        }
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
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ui.ctx().content_rect());
        let pattern_before = self.model.pattern();
        let sounds_before = sound_choices(&self.model);
        let bpm_before = self.model.bpm;
        let eq_before = self.model.eq;

        let playing = self.player.as_ref().is_some_and(Player::is_playing);
        let position = self.player.as_ref().map(|player| Position {
            beats: player.position_beats(),
            seconds: player.elapsed_seconds(),
        });

        let space_pressed = ui.input(|input| input.key_pressed(egui::Key::Space))
            && !ui.ctx().egui_wants_keyboard_input();
        let realignment = realignment_text(&pattern_before);
        // The sliders edit a copy; the model gets it back through its own setter.
        let mut eq = self.model.eq;
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            &mut eq,
            position.filter(|_| playing).map(|position| position.beats),
            &realignment,
            self.audio_error.as_deref(),
            self.status.as_ref(),
        );
        self.model.set_eq(eq.low, eq.mid, eq.high);
        if top_bar.reset_eq {
            self.model.reset_eq();
        }
        let wants_file = ui::track_list(ui, &mut self.model, position.filter(|_| playing));

        if top_bar.play_clicked || space_pressed {
            self.toggle_play();
            self.settle_until = Some(Instant::now() + SETTLE_TIME);
        }
        if let Some(row) = wants_file {
            self.run_sound_dialog(row);
        }
        if let Some(action) = top_bar.file_action {
            self.run_file_action(action);
            // Show the new status and pattern straight away.
            ui.ctx().request_repaint();
        }
        self.arrangement_dirty |=
            self.model.pattern() != pattern_before || sound_choices(&self.model) != sounds_before;
        self.tempo_dirty |= self.model.bpm != bpm_before;
        self.eq_dirty |= self.model.eq != eq_before;
        self.send_changes();

        self.schedule_repaint(ui.ctx(), playing, position);
    }

    /// Asks egui to draw the window again when it can look different, if ever.
    fn schedule_repaint(&mut self, ctx: &egui::Context, playing: bool, position: Option<Position>) {
        let settling = self
            .settle_until
            .is_some_and(|until| Instant::now() < until);
        if !settling {
            self.settle_until = None;
        }
        if let Some(wait) = self.repaint_wait(playing, settling, position) {
            ctx.request_repaint_after(wait);
        }
    }

    /// How long until the window must be drawn again, or `None` if it can wait for input.
    ///
    /// While playing that is when a playhead square or the beat readout moves
    /// on, but never sooner than [`FRAME_INTERVAL`] and never later than
    /// [`MAX_WAIT`]. While `settling` after Play or Stop it is every frame
    /// interval. Standing still, nothing is scheduled: input and file actions
    /// wake the window by themselves.
    fn repaint_wait(
        &self,
        playing: bool,
        settling: bool,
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
        } else {
            return None;
        };
        Some(wait.clamp(FRAME_INTERVAL, MAX_WAIT))
    }

    /// Asks for a file with a native dialog and does what the button says.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in the
    /// `*_to` and `open_from` methods, which need no dialog.
    fn run_file_action(&mut self, action: FileAction) {
        match action {
            FileAction::Open => {
                let picked = FileDialog::new()
                    .add_filter("Pattern", &["json"])
                    .pick_file();
                if let Some(path) = picked {
                    self.open_from(&path);
                }
            }
            FileAction::Save => {
                let picked = FileDialog::new()
                    .add_filter("Pattern", &["json"])
                    .set_file_name("pattern.json")
                    .save_file();
                if let Some(path) = picked {
                    self.save_to(&path);
                }
            }
            FileAction::ExportMidi => {
                let picked = FileDialog::new()
                    .add_filter("MIDI file", &["mid"])
                    .set_file_name("pattern.mid")
                    .save_file();
                if let Some(path) = picked {
                    self.export_midi_to(&path);
                }
            }
            FileAction::ExportWav => {
                let picked = FileDialog::new()
                    .add_filter("WAV audio", &["wav"])
                    .set_file_name("pattern.wav")
                    .save_file();
                if let Some(path) = picked {
                    self.export_wav_to(&path);
                }
            }
        }
    }

    /// Asks for a WAV file with a native dialog and gives it to `row`.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in
    /// [`set_custom_sound`](Self::set_custom_sound), which needs no dialog.
    fn run_sound_dialog(&mut self, row: usize) {
        let picked = FileDialog::new()
            .add_filter("WAV audio", &["wav"])
            .pick_file();
        if let Some(path) = picked {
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
                self.eq_dirty = true;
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
        let eq = self.model.eq.to_settings();
        let (arrangement, problems) = self.resolve_arrangement(EXPORT_SAMPLE_RATE);
        if let Some(problem) = problems.first() {
            let text = format!("Could not export {}: {problem}", file_name(path));
            self.set_status(Err(text));
            return;
        }
        self.export_to(path, |_, tempo, span| {
            wav_bytes(&arrangement, tempo, span, EXPORT_SAMPLE_RATE, eq)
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
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let result = if player.is_playing() {
            player.stop()
        } else {
            player.play()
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
        let sounds: Vec<Sound> = self
            .model
            .rows
            .iter()
            .map(|row| {
                self.library
                    .sound_for(row, sample_rate)
                    .unwrap_or_else(|problem| {
                        problems.push(problem);
                        self.library.builtin(row.instrument, 0, sample_rate)
                    })
            })
            .collect();
        // Sounds of tracks that were removed or changed are no longer needed.
        self.library.retain_used(&self.model.rows);
        // One sound per row, so this cannot fail; if it somehow did, the
        // empty arrangement is silent but safe, and the problem is shown.
        let arrangement = Arrangement::new(self.model.pattern(), sounds).unwrap_or_else(|error| {
            problems.push(error.to_string());
            Arrangement::default()
        });
        // Tell the audio which tracks keep their own tempo, so a change of the
        // master tempo does not move them (the pattern holds their steps
        // converted for the current master tempo).
        let arrangement = match Tempo::new(self.model.bpm) {
            Ok(master) => arrangement.with_own_tempo_tracks(
                master,
                self.model
                    .rows
                    .iter()
                    .map(|row| row.own_bpm.is_some())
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

    /// The rate sounds are made at: the sound device's, or a fixed one without a device.
    fn sample_rate(&self) -> u32 {
        self.player
            .as_ref()
            .map_or(FALLBACK_SAMPLE_RATE, Player::sample_rate)
    }

    /// Gives the audio thread any pattern, sounds, tempo or equalizer it has not seen yet.
    ///
    /// A flag is only cleared once the command was accepted, so a full queue
    /// just means trying again on the next frame.
    fn send_changes(&mut self) {
        if self.player.is_none() {
            return;
        }
        let sample_rate = self.sample_rate();
        // Built before borrowing the player, because it needs `self` as a whole.
        let arrangement = self
            .arrangement_dirty
            .then(|| self.build_arrangement(sample_rate));
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let mut result = Ok(());
        if let Some(arrangement) = arrangement {
            result = player.set_arrangement(arrangement);
            self.arrangement_dirty = result.is_err();
        }
        if self.tempo_dirty && result.is_ok() {
            // The tempo control keeps the value in range, so this only fails
            // for a value that cannot happen; there is nothing to send then.
            result = match Tempo::new(self.model.bpm) {
                Ok(tempo) => player.set_tempo(tempo),
                Err(_) => Ok(()),
            };
            self.tempo_dirty = result.is_err();
        }
        if self.eq_dirty && result.is_ok() {
            result = player.set_eq(self.model.eq.to_settings());
            self.eq_dirty = result.is_err();
        }
        self.report(result);
    }

    /// Shows a real audio problem in the banner. A full queue is not one: it clears itself.
    fn report(&mut self, result: Result<(), AudioError>) {
        match result {
            Ok(()) | Err(AudioError::QueueFull) => {}
            Err(error) => self.audio_error = Some(error.to_string()),
        }
    }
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
mod tests {
    use super::*;
    use drumapp::model::{EqChoice, StepChoice};

    /// A playback position at the default tempo that never changed.
    fn steady(beats: f64) -> Position {
        Position::steady(beats, Model::default().bpm)
    }
    use drumapp_engine::Instrument;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use std::error::Error;
    use std::sync::Arc;

    fn harness() -> Harness<'static, DrumApp> {
        harness_for(DrumApp::new(None, None))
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
    fn the_equalizer_controls_exist() {
        let harness = harness();
        harness.get_by_label("Equalizer low");
        harness.get_by_label("Equalizer mid");
        harness.get_by_label("Equalizer high");
        harness.get_by_label("Reset equalizer");
    }

    #[test]
    fn changing_the_equalizer_in_the_window_marks_it_dirty() {
        let mut harness = harness();
        harness.state_mut().model.set_eq(3, 0, -3);
        harness.run();
        harness.state_mut().eq_dirty = false;
        harness.run();
        assert!(!harness.state().eq_dirty);
        // The Reset button is a change made through the window.
        harness.get_by_label("Reset equalizer").click();
        harness.run();
        assert!(harness.state().eq_dirty);
    }

    #[test]
    fn the_reset_button_makes_the_equalizer_flat() {
        let mut harness = harness();
        harness.state_mut().model.set_eq(3, 0, -3);
        harness.run();
        harness.get_by_label("Reset equalizer").click();
        harness.run();
        assert!(harness.state().model.eq.is_flat());
        assert!(harness.state().eq_dirty);
    }

    #[test]
    fn add_track_adds_a_row() {
        let mut harness = harness();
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
        let mut harness = harness_for(DrumApp::new(
            None,
            Some("no audio output device available".to_owned()),
        ));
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
        let mut saver = DrumApp::new(None, None);
        saver.model.cycle_step(0, 1);
        saver.model.set_own_bpm(1, Some(133));
        saver.model.bpm = 87;
        saver.save_to(&path);
        assert_eq!(status_text(&saver)?, "Saved pattern.json");

        let mut opener = DrumApp::new(None, None);
        opener.arrangement_dirty = false;
        opener.tempo_dirty = false;
        opener.open_from(&path);
        assert_eq!(opener.model, saver.model);
        assert!(opener.arrangement_dirty && opener.tempo_dirty && opener.eq_dirty);
        assert_eq!(status_text(&opener)?, "Opened pattern.json");
        assert_eq!(opener.status.as_ref().map(|s| s.is_error), Some(false));
        Ok(())
    }

    #[test]
    fn opening_a_missing_file_keeps_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = DrumApp::new(None, None);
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
        let mut app = DrumApp::new(None, None);
        app.export_midi_to(&path);
        assert!(std::fs::read(&path)?.starts_with(b"MThd"));
        assert_eq!(status_text(&app)?, "Exported 30 beats to groove.mid");
        Ok(())
    }

    #[test]
    fn exporting_wav_writes_a_wav_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let mut app = DrumApp::new(None, None);
        app.export_wav_to(&path);
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert_eq!(status_text(&app)?, "Exported 30 beats to groove.wav");
        Ok(())
    }

    #[test]
    fn exporting_wav_applies_the_equalizer() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let flat = directory.path().join("flat.wav");
        let boosted = directory.path().join("boosted.wav");
        let mut app = DrumApp::new(None, None);
        app.export_wav_to(&flat);
        app.model.set_eq(12, -12, 12);
        app.export_wav_to(&boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // Back to flat gives the first file again.
        app.model.reset_eq();
        app.export_wav_to(&boosted);
        assert_eq!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        Ok(())
    }

    #[test]
    fn exporting_an_empty_pattern_is_an_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = DrumApp::new(None, None);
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
        let mut app = DrumApp::new(None, None);
        let (before, problems) = app.resolve_arrangement(app.sample_rate());
        assert_eq!(problems, Vec::<String>::new());

        app.arrangement_dirty = false;
        app.set_custom_sound(0, path.clone());
        assert!(app.arrangement_dirty);
        assert_eq!(
            app.model.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::Custom(path))
        );
        let (after, problems) = app.resolve_arrangement(app.sample_rate());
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
        let mut app = DrumApp::new(None, None);
        app.set_custom_sound(0, first);
        app.set_custom_sound(1, second.clone());
        let _ = app.resolve_arrangement(app.sample_rate());
        assert_eq!(app.library.cached_files(), 2);

        // Track 1 goes back to a built-in sound: its file is not needed.
        app.model.set_sound(1, SoundChoice::Builtin(0));
        let _ = app.resolve_arrangement(app.sample_rate());
        assert_eq!(app.library.cached_files(), 1);

        // Replacing the whole model (as opening a file does) frees the rest.
        app.model = Model::default();
        let _ = app.resolve_arrangement(app.sample_rate());
        assert_eq!(app.library.cached_files(), 0);
        // A file that is used again is simply read again.
        app.set_custom_sound(0, second);
        let (arrangement, problems) = app.resolve_arrangement(app.sample_rate());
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
        use drumapp_audio::Sequencer;

        const RATE: u32 = 8_000;
        // One track on its own 120 bpm; the master tempo is the thing that moves.
        let render = |changes: &[(usize, u16)]| -> Result<Vec<f32>, Box<dyn Error>> {
            let mut app = DrumApp::new(None, None);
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
        let mut app = DrumApp::new(None, None);
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        let arrangement = app.build_arrangement(app.sample_rate());
        // Playback still works, with the instrument's first built-in sound.
        let expected = app
            .library
            .builtin(Instrument::Kick, 0, FALLBACK_SAMPLE_RATE);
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
        let mut app = DrumApp::new(None, None);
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
        let mut app = DrumApp::new(None, None);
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
        let app = DrumApp::new(None, None);
        assert_eq!(app.repaint_wait(false, false, None), None);
    }

    #[test]
    fn playing_waits_for_the_next_visible_change() {
        let app = DrumApp::new(None, None);
        // Default pattern at 100 bpm: sixteenths of 150 ms.
        assert_eq!(
            app.repaint_wait(true, false, Some(steady(0.0))),
            Some(Duration::from_millis(150))
        );
    }

    #[test]
    fn playing_never_draws_faster_than_the_frame_interval() {
        let app = DrumApp::new(None, None);
        // A hair before a step: the wait would be microseconds, but is capped.
        assert_eq!(
            app.repaint_wait(true, false, Some(steady(0.249_999))),
            Some(FRAME_INTERVAL)
        );
        assert_eq!(
            app.repaint_wait(false, true, None),
            Some(FRAME_INTERVAL),
            "settling after Play or Stop draws at the frame interval too"
        );
    }

    #[test]
    fn playing_without_a_known_position_still_polls() {
        let app = DrumApp::new(None, None);
        assert_eq!(app.repaint_wait(true, false, None), Some(MAX_WAIT));
        assert_eq!(
            app.repaint_wait(true, false, Some(steady(f64::NAN))),
            Some(MAX_WAIT)
        );
    }

    /// Presses Play against the real sound output and checks the UI follows.
    ///
    /// Ignored because it needs an audio device and makes a short sound: run
    /// it by hand with `cargo test -p drumapp -- --ignored real_output`.
    #[test]
    #[ignore = "needs an audio output device and is audible"]
    fn plays_through_the_real_output() -> Result<(), Box<dyn Error>> {
        let player = Player::new(Tempo::new(100)?)?;
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .build_ui_state(
                |ui, app: &mut DrumApp| app.show(ui),
                DrumApp::new(Some(player), None),
            );
        harness.step();
        harness.get_by_label("Play").click();
        harness.step();
        // Give the audio thread time to pick up the command and advance.
        std::thread::sleep(std::time::Duration::from_millis(700));
        harness.step();
        harness.step();
        harness.get_by_label("Stop");
        harness.get_by_label_contains("Beat 2");
        let app = harness.state();
        assert!(app.audio_error.is_none());
        assert!(app.player.as_ref().is_some_and(Player::is_playing));
        Ok(())
    }

    /// Renders `app` in `theme` at `size` and compares it with `tests/snapshots/{name}.png`.
    fn snapshot_of(app: DrumApp, theme: egui::Theme, size: egui::Vec2, name: &str) {
        let mut harness = Harness::builder()
            .with_size(size)
            .with_theme(theme)
            .wgpu()
            .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), app);
        theme::install(&harness.ctx);
        harness.run();
        harness.snapshot(name);
    }

    /// An app in a busier state, to judge the design: a tuplet track, a track with
    /// its own tempo, a boosted equalizer, a status message and a notation error.
    fn busy_app() -> DrumApp {
        let mut app = DrumApp::new(None, Some("no audio output device available".to_owned()));
        if let Some(row) = app.model.rows.get_mut(1) {
            row.step = StepChoice::DEFAULT_TUPLET;
        }
        app.model.set_own_bpm(2, Some(133));
        app.model.set_eq(4, -3, 6);
        app.model.set_notation(3, "X.x?");
        app.set_status(Ok("Saved groove.json".to_owned()));
        app
    }

    /// Renders the default window to `tests/snapshots/default_ui.png`.
    ///
    /// Ignored because pixels depend on the GPU: run it by hand with
    /// `cargo test -p drumapp -- --ignored snapshot` (set `UPDATE_SNAPSHOTS=1`
    /// to rewrite the pictures). The light, busy and narrow variants follow.
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_of_the_default_ui() {
        let size = egui::vec2(1000.0, 560.0);
        snapshot_of(
            DrumApp::new(None, None),
            egui::Theme::Dark,
            size,
            "default_ui",
        );
    }

    /// The light theme; see [`snapshot_of_the_default_ui`].
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_of_the_light_ui() {
        let size = egui::vec2(1000.0, 560.0);
        snapshot_of(
            DrumApp::new(None, None),
            egui::Theme::Light,
            size,
            "default_ui_light",
        );
    }

    /// Renders the window as it looks while playing, with the playhead part-way
    /// through the pattern. There is no sound output: the drawing code is
    /// simply handed a made-up position.
    fn snapshot_playing(theme: egui::Theme, name: &str) {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .with_theme(theme)
            .wgpu()
            .build_ui_state(
                |ui, (model, eq): &mut (Model, EqChoice)| {
                    theme::paint_backdrop(
                        ui.painter(),
                        theme::theme_of(ui),
                        ui.ctx().content_rect(),
                    );
                    let mut bpm = model.bpm;
                    let realignment = realignment_text(&model.pattern());
                    ui::top_bar(ui, &mut bpm, eq, Some(1.3), &realignment, None, None);
                    ui::track_list(ui, model, Some(steady(1.3)));
                },
                (Model::default(), EqChoice::default()),
            );
        theme::install(&harness.ctx);
        harness.run();
        harness.snapshot(name);
    }

    /// The playing window in the dark theme; see [`snapshot_of_the_default_ui`].
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_while_playing() {
        snapshot_playing(egui::Theme::Dark, "playing_ui");
    }

    /// The playing window in the light theme; see [`snapshot_of_the_default_ui`].
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_while_playing_light() {
        snapshot_playing(egui::Theme::Light, "playing_ui_light");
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

    /// The narrowest supported window; see [`snapshot_of_the_default_ui`].
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_of_a_narrow_ui() {
        let size = egui::vec2(820.0, 640.0);
        snapshot_of(busy_app(), egui::Theme::Dark, size, "narrow_ui");
    }

    /// A wide window; see [`snapshot_of_the_default_ui`].
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_of_a_wide_ui() {
        let size = egui::vec2(1400.0, 640.0);
        snapshot_of(busy_app(), egui::Theme::Dark, size, "wide_ui");
    }
}
