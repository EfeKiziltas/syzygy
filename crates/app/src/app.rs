//! The application: ties the editable [`Model`] to the audio [`Player`].

use drumapp_audio::{AudioError, Player};
use drumapp_engine::Tempo;
use eframe::egui;

use crate::model::{Model, realignment_text};
use crate::ui;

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
        let play_clicked = ui::top_bar(
            ui,
            &mut self.model.bpm,
            position.filter(|_| playing),
            &realignment,
            self.audio_error.as_deref(),
        );
        ui::track_list(ui, &mut self.model, position.filter(|_| playing));

        if play_clicked || space_pressed {
            self.toggle_play();
        }
        self.pattern_dirty |= self.model.pattern() != pattern_before;
        self.tempo_dirty |= self.model.bpm != bpm_before;
        self.send_changes();

        if playing {
            // Keep drawing so the playhead moves.
            ui.ctx().request_repaint();
        }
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
