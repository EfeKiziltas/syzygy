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

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use syzygy_audio::{Arrangement, Metronome, StripSettings, Transport};
use syzygy_engine::{Step, Tempo};
use syzygy_player::AudioError;

use crate::menu::Export;

/// The sound output, as far as the window is concerned.
///
/// The real implementation is `syzygy_player::Player`; see its documentation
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

    /// Replace the playing document, its tempo and master in one command.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn open_pattern(
        &mut self,
        arrangement: Arrangement,
        tempo: Tempo,
        master: StripSettings,
    ) -> Result<(), AudioError>;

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

    /// Plays the sound of one track once, now, playing or stopped.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn strike(&mut self, track: usize, step: Step) -> Result<(), AudioError>;

    /// Switches the metronome on, changes it, or with `None` switches it off.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn set_metronome(&mut self, metronome: Option<Metronome>) -> Result<(), AudioError>;

    /// Has the click of the metronome heard once, now, playing or stopped.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::QueueFull`] when the audio thread is behind.
    fn click(&mut self) -> Result<(), AudioError>;

    /// The master and local clocks from one publication by the audio thread.
    fn playback(&self) -> syzygy_player::Playback;

    /// How often the positions are published, once known.
    fn buffer_duration(&self) -> Option<Duration>;

    /// What the audio thread is doing.
    fn transport(&self) -> Transport;

    /// Whether the output was lost (the device went away) and is of no further use.
    fn has_failed(&self) -> bool;

    /// How long a sound takes from being rendered to being heard, once known.
    fn output_latency(&self) -> Option<Duration>;
    /// Underruns and overloads reported since this output opened.
    fn overruns(&self) -> u64;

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
    /// Where to write an export.
    Export(Export),
    /// A WAV file to use as a track's sound.
    LoadSound,
}

impl FileRequest {
    /// The kind of file: what a person calls it, and its extension.
    pub const fn file_type(self) -> (&'static str, &'static str) {
        match self {
            Self::OpenPattern | Self::SavePattern => ("Pattern", "json"),
            Self::Export(Export::Midi) => ("MIDI file", "mid"),
            Self::Export(Export::Wav) | Self::LoadSound => ("WAV audio", "wav"),
            Self::Export(Export::Overview) => ("SVG image", "svg"),
        }
    }

    /// What a new file is called when there is nothing to name it after; `None`
    /// when a file that exists is asked for.
    pub const fn general_name(self) -> Option<&'static str> {
        match self {
            Self::OpenPattern | Self::LoadSound => None,
            Self::SavePattern | Self::Export(Export::Midi | Export::Wav) => Some("pattern"),
            Self::Export(Export::Overview) => Some("overview"),
        }
    }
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
    let name = request.general_name().map(|general| {
        let (_, extension) = request.file_type();
        let stem = file
            .and_then(Path::file_stem)
            .map_or_else(|| general.into(), |stem| stem.to_string_lossy());
        format!("{stem}.{extension}")
    });
    Suggestion { name, folder }
}

/// The folder for the app's own files, given the user's home folder and
/// `XDG_DATA_HOME`.
///
/// On macOS that is `~/Library/Application Support/Syzygy`, elsewhere
/// `$XDG_DATA_HOME/syzygy` or `~/.local/share/syzygy`. `None` when there is no
/// home folder to put it in.
pub fn data_folder(
    home: Option<OsString>,
    xdg_data_home: Option<OsString>,
    macos: bool,
) -> Option<PathBuf> {
    let home = home.filter(|home| !home.is_empty()).map(PathBuf::from)?;
    Some(if macos {
        home.join("Library/Application Support/Syzygy")
    } else {
        xdg_data_home
            .filter(|folder| !folder.is_empty())
            .map_or_else(|| home.join(".local/share"), PathBuf::from)
            .join("syzygy")
    })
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

    /// The folder for the files the app keeps for itself: the session, the
    /// recovery copy and the user's instruments. `None` when there is no place
    /// for them.
    fn data_folder(&self) -> Option<PathBuf>;

    /// Start a batch of missing sounds and wake the window when ready.
    fn synthesise(
        &mut self,
        work: syzygy_document::sound_library::Synthesis,
    ) -> syzygy::background::Reply<syzygy_document::sound_library::Prepared>;

    /// Runs `job` on another thread, so that slow work does not freeze the window.
    fn spawn(&mut self, job: syzygy::background::Job);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name and folder proposed for `request`.
    fn proposed(request: FileRequest, file: Option<&str>) -> (Option<String>, Option<PathBuf>) {
        let Suggestion { name, folder } = suggestion(request, file.map(Path::new));
        (name, folder)
    }

    /// The app's folder for these values of `HOME` and `XDG_DATA_HOME`.
    fn folder(home: Option<&str>, xdg: Option<&str>, macos: bool) -> Option<PathBuf> {
        data_folder(home.map(OsString::from), xdg.map(OsString::from), macos)
    }

    #[test]
    fn the_folder_is_in_application_support_on_a_mac() {
        assert_eq!(
            folder(Some("/Users/ada"), Some("/ignored"), true),
            Some(PathBuf::from(
                "/Users/ada/Library/Application Support/Syzygy"
            ))
        );
    }

    #[test]
    fn elsewhere_it_follows_the_xdg_data_folder_or_falls_back_to_the_home_folder() {
        for (xdg, expected) in [
            (Some("/data"), "/data/syzygy"),
            (Some(""), "/home/ada/.local/share/syzygy"),
            (None, "/home/ada/.local/share/syzygy"),
        ] {
            assert_eq!(
                folder(Some("/home/ada"), xdg, false),
                Some(PathBuf::from(expected))
            );
        }
    }

    #[test]
    fn without_a_home_folder_there_is_no_place() {
        assert_eq!(folder(None, Some("/data"), true), None);
        assert_eq!(folder(Some(""), None, false), None);
    }

    #[test]
    fn each_file_dialog_has_the_right_label_and_extension() {
        for (request, expected) in [
            (FileRequest::OpenPattern, ("Pattern", "json")),
            (FileRequest::SavePattern, ("Pattern", "json")),
            (FileRequest::LoadSound, ("WAV audio", "wav")),
            (FileRequest::Export(Export::Midi), ("MIDI file", "mid")),
            (FileRequest::Export(Export::Wav), ("WAV audio", "wav")),
            (FileRequest::Export(Export::Overview), ("SVG image", "svg")),
        ] {
            assert_eq!(request.file_type(), expected, "{request:?}");
        }
    }

    #[test]
    fn with_no_file_the_general_names_are_proposed() {
        for (request, name) in [
            (FileRequest::OpenPattern, None),
            (FileRequest::LoadSound, None),
            (FileRequest::SavePattern, Some("pattern.json")),
            (FileRequest::Export(Export::Midi), Some("pattern.mid")),
            (FileRequest::Export(Export::Wav), Some("pattern.wav")),
            (FileRequest::Export(Export::Overview), Some("overview.svg")),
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
            (FileRequest::Export(Export::Midi), Some("seven.mid")),
            (FileRequest::Export(Export::Wav), Some("seven.wav")),
            (FileRequest::Export(Export::Overview), Some("seven.svg")),
        ] {
            assert_eq!(
                proposed(request, Some("/music/seven.json")),
                (name.map(str::to_owned), Some(PathBuf::from("/music")))
            );
        }
        // A bare file name has no folder to start in. The name is taken as it is,
        // not as the window would show it.
        assert_eq!(
            proposed(FileRequest::Export(Export::Wav), Some("a\u{202e}b.c.json")),
            (Some("a\u{202e}b.c.wav".to_owned()), None)
        );
    }
}
