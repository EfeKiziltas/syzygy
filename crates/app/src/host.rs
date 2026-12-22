//! What the application needs from the machine it runs on.
//!
//! Playing sound, asking the user for a file, reading the clock and starting
//! a thread all need real hardware, a person or the operating system. They are behind two small traits so the window
//! can be tested without either: the tests give it a fake that records what
//! it was asked and answers as the test says.
//!
//! The window holds them as trait objects (`Box<dyn ...>`) and not as type
//! parameters. A type parameter would spread to everything that mentions the
//! window (the drawing code, the tests, the `eframe` glue), while the one
//! indirect call per frame or per click that a trait object costs is far too
//! small to measure.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use syzygy_audio::{Arrangement, AudioError, StripSettings};
use syzygy_engine::Tempo;

/// The sound output, as far as the window is concerned.
///
/// The real implementation is `syzygy_audio::Player`; see its documentation
/// for what each method does.
pub trait AudioOutput {
    /// Restarts playback from beat 0.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn play(&mut self) -> Result<(), AudioError>;

    /// Stops new strokes; sounds already playing ring out.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn stop(&mut self) -> Result<(), AudioError>;

    /// Changes the tempo without losing the musical position.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn set_tempo(&mut self, tempo: Tempo) -> Result<(), AudioError>;

    /// Swaps the pattern and its sounds without losing the musical position.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn set_arrangement(&mut self, arrangement: Arrangement) -> Result<(), AudioError>;

    /// Changes the volume and equalizer of the whole mix.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn set_master(&mut self, settings: StripSettings) -> Result<(), AudioError>;

    /// Changes the volume and equalizer of one track, without a new arrangement.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn set_track_strip(&mut self, track: usize, settings: StripSettings) -> Result<(), AudioError>;

    /// The current position in beats, for display.
    fn position_beats(&self) -> f64;

    /// The position of one track on its own clock, in its own beats, for display.
    fn track_position_beats(&self, track: usize) -> f64;

    /// How often the positions are published, once known.
    fn buffer_duration(&self) -> Option<Duration>;

    /// Whether the audio thread is scheduling strokes.
    fn is_playing(&self) -> bool;

    /// Whether the output was lost (the device went away) and is of no further use.
    fn has_failed(&self) -> bool;

    /// How long a sound takes from being rendered to being heard, once known.
    fn output_latency(&self) -> Option<Duration>;

    /// The sample rate of the output device, in Hz.
    fn sample_rate(&self) -> u32;
}

/// Which file the window wants the user to pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRequest {
    /// A pattern file to open.
    OpenPattern,
    /// Where to save the pattern.
    SavePattern,
    /// Where to write the MIDI export.
    ExportMidi,
    /// Where to write the WAV export.
    ExportWav,
    /// Where to write the overview, an SVG file.
    ExportOverview,
    /// A WAV file to use as a track's sound.
    LoadSound,
}

/// What a file dialog should propose to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The file name to fill in, if any.
    pub name: Option<String>,
    /// The folder to start in, if any.
    pub folder: Option<PathBuf>,
}

/// What to propose for `request` while the pattern belongs to `file`.
///
/// A new file is named after the open one, or gets a general name when there is
/// none. Every dialog starts in the folder of the open file.
pub fn suggestion(request: FileRequest, file: Option<&Path>) -> Suggestion {
    let folder = file
        .and_then(Path::parent)
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(Path::to_owned);
    let name = match request {
        FileRequest::OpenPattern | FileRequest::LoadSound => None,
        FileRequest::SavePattern => Some(("pattern", "json")),
        FileRequest::ExportMidi => Some(("pattern", "mid")),
        FileRequest::ExportWav => Some(("pattern", "wav")),
        FileRequest::ExportOverview => Some(("overview", "svg")),
    }
    .map(|(general, extension)| {
        let stem = file
            .and_then(Path::file_stem)
            .map_or_else(|| general.into(), |stem| stem.to_string_lossy());
        format!("{stem}.{extension}")
    });
    Suggestion { name, folder }
}

/// The parts of the machine the window cannot do without a person or a device.
pub trait Host {
    /// Opens the sound output, or says in a sentence why it cannot.
    ///
    /// # Errors
    ///
    /// Returns the reason as text, ready to show in the window.
    fn open_audio(&mut self, tempo: Tempo) -> Result<Box<dyn AudioOutput>, String>;

    /// Asks the user for a file, proposing what `suggestion` says. `None` means
    /// they cancelled.
    fn pick_file(&mut self, request: FileRequest, suggestion: &Suggestion) -> Option<PathBuf>;

    /// The current time, for work that must not happen too often.
    fn now(&self) -> Instant;

    /// Where a copy of the pattern is kept when the app is ended by the system
    /// before the user could be asked about unsaved changes. `None` when there
    /// is no place for it.
    fn recovery_file(&self) -> Option<PathBuf>;

    /// Runs `job` on another thread, so that slow work does not freeze the window.
    fn spawn(&mut self, job: Box<dyn FnOnce() + Send>);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name and folder proposed for `request`.
    fn proposed(request: FileRequest, file: Option<&str>) -> (Option<String>, Option<PathBuf>) {
        let Suggestion { name, folder } = suggestion(request, file.map(Path::new));
        (name, folder)
    }

    #[test]
    fn with_no_file_the_general_names_are_proposed() {
        for (request, name) in [
            (FileRequest::OpenPattern, None),
            (FileRequest::LoadSound, None),
            (FileRequest::SavePattern, Some("pattern.json")),
            (FileRequest::ExportMidi, Some("pattern.mid")),
            (FileRequest::ExportWav, Some("pattern.wav")),
            (FileRequest::ExportOverview, Some("overview.svg")),
        ] {
            assert_eq!(proposed(request, None), (name.map(str::to_owned), None));
        }
    }

    #[test]
    fn with_a_file_its_name_and_folder_are_proposed() {
        for (request, name) in [
            (FileRequest::OpenPattern, None),
            (FileRequest::LoadSound, None),
            (FileRequest::SavePattern, Some("seven.json")),
            (FileRequest::ExportMidi, Some("seven.mid")),
            (FileRequest::ExportWav, Some("seven.wav")),
            (FileRequest::ExportOverview, Some("seven.svg")),
        ] {
            assert_eq!(
                proposed(request, Some("/music/seven.json")),
                (name.map(str::to_owned), Some(PathBuf::from("/music")))
            );
        }
        // A bare file name has no folder to start in. The name is taken as it is,
        // not as the window would show it.
        assert_eq!(
            proposed(FileRequest::ExportWav, Some("a\u{202e}b.c.json")),
            (Some("a\u{202e}b.c.wav".to_owned()), None)
        );
    }
}
