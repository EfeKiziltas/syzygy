//! The application: ties the editable [`Model`] to the audio [`Player`].

use std::error::Error;
use std::path::Path;

use drumapp_audio::{AudioError, Player};
use drumapp_engine::{Beats, Pattern, Tempo};
use drumapp_export::{ExportError, export_span, midi_bytes, wav_bytes};
use eframe::egui;
use rfd::FileDialog;

use crate::model::{Model, mixed_number, realignment_text, unit};
use crate::storage;
use crate::ui::{self, FileAction, Status};

/// The sample rate of exported WAV files, in frames per second.
const EXPORT_SAMPLE_RATE: u32 = 48_000;

/// The drumapp window.
pub struct DrumApp {
    /// What the user is editing.
    model: Model,
    /// The sound output, or `None` when it could not be opened.
    player: Option<Player>,
    /// Why there is no sound, or the last audio problem, for the banner.
    audio_error: Option<String>,
    /// The audio thread has not yet been given the latest pattern.
    pattern_dirty: bool,
    /// The audio thread has not yet been given the latest tempo.
    tempo_dirty: bool,
    /// The result of the last open, save or export, for the top bar.
    status: Option<Status>,
}

impl DrumApp {
    /// Builds the app. Pass `None` for `player` to run without sound, as the tests do.
    pub fn new(player: Option<Player>, audio_error: Option<String>) -> Self {
        Self {
            model: Model::default(),
            player,
            audio_error,
            pattern_dirty: true,
            tempo_dirty: true,
            status: None,
        }
    }

    /// Draws one frame and handles everything it triggers.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let pattern_before = self.model.pattern();
        let bpm_before = self.model.bpm;

        let playing = self.player.as_ref().is_some_and(Player::is_playing);
        let position = self.player.as_ref().map(Player::position_beats);

        let space_pressed = ui.input(|input| input.key_pressed(egui::Key::Space))
            && !ui.ctx().egui_wants_keyboard_input();
        let realignment = realignment_text(&pattern_before);
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            position.filter(|_| playing),
            &realignment,
            self.audio_error.as_deref(),
            self.status.as_ref(),
        );
        ui::track_list(ui, &mut self.model, position.filter(|_| playing));

        if top_bar.play_clicked || space_pressed {
            self.toggle_play();
        }
        if let Some(action) = top_bar.file_action {
            self.run_file_action(action);
            // Show the new status and pattern straight away.
            ui.ctx().request_repaint();
        }
        self.pattern_dirty |= self.model.pattern() != pattern_before;
        self.tempo_dirty |= self.model.bpm != bpm_before;
        self.send_changes();

        if playing {
            // Keep drawing so the playhead moves.
            ui.ctx().request_repaint();
        }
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

    /// Replaces the model with the pattern in the file at `path` and tells the status line.
    ///
    /// On failure the current model is left as it was.
    fn open_from(&mut self, path: &Path) {
        match storage::load(path) {
            Ok(model) => {
                self.model = model;
                // The comparison in `show` cannot see a replaced model, so say so explicitly.
                self.pattern_dirty = true;
                self.tempo_dirty = true;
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
    fn export_wav_to(&mut self, path: &Path) {
        self.export_to(path, |pattern, tempo, span| {
            wav_bytes(pattern, tempo, span, EXPORT_SAMPLE_RATE)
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

    /// Gives the audio thread any pattern or tempo it has not seen yet.
    ///
    /// A flag is only cleared once the command was accepted, so a full queue
    /// just means trying again on the next frame.
    fn send_changes(&mut self) {
        let Some(player) = self.player.as_mut() else {
            return;
        };
        let mut result = Ok(());
        if self.pattern_dirty {
            result = player.set_pattern(self.model.pattern());
            self.pattern_dirty = result.is_err();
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

/// The last part of a path, for messages. Falls back to the whole path.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

impl eframe::App for DrumApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use std::error::Error;

    fn harness() -> Harness<'static, DrumApp> {
        Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .build_ui_state(
                |ui, app: &mut DrumApp| app.show(ui),
                DrumApp::new(None, None),
            )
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
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .build_ui_state(
                |ui, app: &mut DrumApp| app.show(ui),
                DrumApp::new(None, Some("no audio output device available".to_owned())),
            );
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
        opener.pattern_dirty = false;
        opener.tempo_dirty = false;
        opener.open_from(&path);
        assert_eq!(opener.model, saver.model);
        assert!(opener.pattern_dirty && opener.tempo_dirty);
        assert_eq!(status_text(&opener)?, "Opened pattern.json");
        assert_eq!(opener.status.as_ref().map(|s| s.is_error), Some(false));
        Ok(())
    }

    #[test]
    fn opening_a_missing_file_keeps_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = DrumApp::new(None, None);
        app.pattern_dirty = false;
        app.tempo_dirty = false;
        app.open_from(&directory.path().join("missing.json"));
        assert_eq!(app.model, Model::default());
        assert!(!app.pattern_dirty && !app.tempo_dirty);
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
        harness.get_by_label_contains("Beat 2.");
        let app = harness.state();
        assert!(app.audio_error.is_none());
        assert!(app.player.as_ref().is_some_and(Player::is_playing));
        Ok(())
    }

    /// Renders the default window to `tests/snapshots/default_ui.png`.
    ///
    /// Ignored because pixels depend on the GPU: run it by hand with
    /// `cargo test -p drumapp -- --ignored snapshot` (set `UPDATE_SNAPSHOTS=1`
    /// to rewrite the picture).
    #[test]
    #[ignore = "needs a GPU and its pixels differ between machines"]
    fn snapshot_of_the_default_ui() {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 560.0))
            .wgpu()
            .build_ui_state(
                |ui, app: &mut DrumApp| app.show(ui),
                DrumApp::new(None, None),
            );
        harness.run();
        harness.snapshot("default_ui");
    }
}
