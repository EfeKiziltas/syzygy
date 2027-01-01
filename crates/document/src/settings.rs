//! What the app remembers about its user, from one launch to the next, and that
//! belongs to no pattern.
//!
//! ```json
//! {
//!   "version": 1,
//!   "metronome": {
//!     "on": true,
//!     "sound": "wood_block",
//!     "volume": 80,
//!     "beats_per_bar": 7,
//!     "count_in": "one_bar",
//!     "while_playing": true
//!   }
//! }
//! ```

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use syzygy_audio::{ClickSound, CountIn};
use syzygy_engine::BeatsPerBar;
use thiserror::Error;

use crate::files::{ReadError, read_limited, write_atomically};
use crate::metronome::MetronomeChoice;
use crate::volume::Volume;

/// The name of the file in the app's own folder.
pub const FILE_NAME: &str = "settings.json";
/// The version of the file that this app writes. It reads this one and those before.
///
/// It has to go up with the first release that has a setting, or a value of one, that
/// the release before did not have. That one then says that the file is from a later
/// version; otherwise it would call the file broken.
const VERSION: u32 = 1;
/// The biggest file that is read, in bytes. It has a few hundred.
const MAX_BYTES: u64 = 64 * 1024;

/// Everything that is remembered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    /// The metronome.
    pub metronome: MetronomeChoice,
}

/// Why the settings cannot be read or written.
#[derive(Debug, Error)]
pub enum SettingsError {
    /// The file could not be read.
    #[error("the file could not be read: {0}")]
    Read(#[from] ReadError),
    /// The file could not be written.
    #[error("the file could not be written: {0}")]
    Write(#[from] std::io::Error),
    /// The file does not hold settings.
    #[error("the file is broken: {0}")]
    Json(#[from] serde_json::Error),
    /// The file is from a later version of the app.
    #[error("the file is of version {0}, which this version does not know")]
    UnknownVersion(u32),
    /// A number is not one that its setting can have.
    #[error("the file is broken: {name} cannot be {value}")]
    OutOfRange {
        /// Which setting it is.
        name: &'static str,
        /// What the file says.
        value: u8,
    },
}

/// The file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDto {
    version: u32,
    metronome: MetronomeDto,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MetronomeDto {
    on: bool,
    #[serde(with = "ClickSoundDto")]
    sound: ClickSound,
    volume: u8,
    beats_per_bar: u8,
    #[serde(with = "CountInDto")]
    count_in: CountIn,
    #[serde(default = "yes")]
    while_playing: bool,
}

/// What a file means that does not say whether to click while playing.
const fn yes() -> bool {
    true
}

/// What the file calls each click. One that is missing here does not compile.
#[derive(Serialize, Deserialize)]
#[serde(remote = "ClickSound", rename_all = "snake_case")]
enum ClickSoundDto {
    Click,
    WoodBlock,
    Beep,
}

/// What the file calls each length of a count-in. One that is missing here does not
/// compile.
#[derive(Serialize, Deserialize)]
#[serde(remote = "CountIn", rename_all = "snake_case")]
enum CountInDto {
    Off,
    OneBar,
    TwoBars,
}

impl Settings {
    fn to_json(self) -> Result<String, SettingsError> {
        // Every setting by its name, so that a new one cannot be forgotten here.
        let Self {
            metronome:
                MetronomeChoice {
                    on,
                    sound,
                    volume,
                    beats_per_bar,
                    count_in,
                    while_playing,
                },
        } = self;
        let file = FileDto {
            version: VERSION,
            metronome: MetronomeDto {
                on,
                sound,
                volume: volume.percent(),
                beats_per_bar: beats_per_bar.get(),
                count_in,
                while_playing,
            },
        };
        let mut text = serde_json::to_string_pretty(&file)?;
        text.push('\n');
        Ok(text)
    }

    fn from_json(text: &[u8]) -> Result<Self, SettingsError> {
        /// Just the version, so a later file is reported as such.
        #[derive(Deserialize)]
        struct Probe {
            version: u32,
        }
        let probe: Probe = serde_json::from_slice(text)?;
        if !(1..=VERSION).contains(&probe.version) {
            return Err(SettingsError::UnknownVersion(probe.version));
        }
        let FileDto {
            version: _,
            metronome:
                MetronomeDto {
                    on,
                    sound,
                    volume,
                    beats_per_bar,
                    count_in,
                    while_playing,
                },
        } = serde_json::from_slice(text)?;
        let out_of_range = |name, value| SettingsError::OutOfRange { name, value };
        Ok(Self {
            metronome: MetronomeChoice {
                on,
                sound,
                volume: Volume::new(volume).ok_or_else(|| out_of_range("volume", volume))?,
                beats_per_bar: BeatsPerBar::new(beats_per_bar)
                    .ok_or_else(|| out_of_range("beats_per_bar", beats_per_bar))?,
                count_in,
                while_playing,
            },
        })
    }
}

/// The file that the settings are kept in.
///
/// Two windows share it, and neither sees what the other changes: the next launch
/// has the settings of the window in which something was changed last.
#[derive(Debug)]
pub struct SettingsFile {
    /// Where it is; `None` when nothing can be kept.
    path: Option<PathBuf>,
    /// What was read from it, or written to it last.
    kept: Settings,
    /// What could not be written, and why.
    refused: Option<(Settings, SettingsError)>,
}

impl SettingsFile {
    /// The settings in the file at `path`, or else those of a first launch.
    ///
    /// A file that cannot be read is left alone, and nothing is kept then: writing
    /// would lose what is in it. The last value says why.
    #[must_use]
    pub fn open(path: Option<PathBuf>) -> (Settings, Self, Option<SettingsError>) {
        let (kept, path, problem) = match path.as_deref().map(read).transpose() {
            Ok(settings) => (settings.unwrap_or_default(), path, None),
            Err(problem) => (Settings::default(), None, Some(problem)),
        };
        let file = Self {
            path,
            kept,
            refused: None,
        };
        (kept, file, problem)
    }

    /// Writes `settings`, unless they are in the file already or were
    /// [refused](Self::problem): those are tried again when they change.
    pub fn keep(&mut self, settings: Settings) {
        let refused = self.refused.as_ref().map(|(refused, _)| *refused);
        if refused != Some(settings) {
            self.keep_now(settings);
        }
    }

    /// Writes `settings`, unless they are in the file already.
    pub fn keep_now(&mut self, settings: Settings) {
        self.refused = None;
        if let Some(path) = self.path.as_deref().filter(|_| self.kept != settings) {
            match write(path, settings) {
                Ok(()) => self.kept = settings,
                Err(problem) => self.refused = Some((settings, problem)),
            }
        }
    }

    /// Why the settings of the last [`keep`](Self::keep) are not in the file, if they
    /// could not be written.
    #[must_use]
    pub fn problem(&self) -> Option<&SettingsError> {
        self.refused.as_ref().map(|(_, problem)| problem)
    }
}

/// Writes `settings` to the file at `path`, and makes its folder if there is none.
fn write(path: &Path, settings: Settings) -> Result<(), SettingsError> {
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))?;
    // The file may have been replaced since launch. Only another readable
    // settings file (or no file) is safe to replace.
    read(path)?;
    write_atomically(path, settings.to_json()?.as_bytes())?;
    Ok(())
}

/// The settings in the file at `path`; those of a first launch if there is none yet.
fn read(path: &Path) -> Result<Settings, SettingsError> {
    match read_limited(path, MAX_BYTES) {
        Ok(text) => Settings::from_json(&text),
        Err(ReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(Settings::default())
        }
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    type TestResult = Result<(), Box<dyn Error>>;

    /// None of them as at the first launch.
    fn changed() -> Result<Settings, Box<dyn Error>> {
        Ok(Settings {
            metronome: MetronomeChoice {
                on: true,
                sound: ClickSound::WoodBlock,
                volume: Volume::clamped(35),
                beats_per_bar: BeatsPerBar::new(7).ok_or("no bar of 7")?,
                count_in: CountIn::TwoBars,
                while_playing: false,
            },
        })
    }

    const CHANGED: &str = r#"{
  "version": 1,
  "metronome": {
    "on": true,
    "sound": "wood_block",
    "volume": 35,
    "beats_per_bar": 7,
    "count_in": "two_bars",
    "while_playing": false
  }
}
"#;

    /// A file, and what is read from it when the [`changed`] settings were kept there:
    /// a setting that came later has its default.
    type Example = (&'static str, fn(Settings) -> Settings);

    /// One of each version, the first one first.
    const OF_EVERY_VERSION: [Example; VERSION as usize] = [(
        r#"{
  "version": 1,
  "metronome": {
    "on": true, "sound": "wood_block", "volume": 35, "beats_per_bar": 7, "count_in": "two_bars",
    "while_playing": false
  }
}"#,
        |changed| Settings {
            metronome: changed.metronome,
        },
    )];

    #[test]
    fn a_file_of_every_version_is_read() -> TestResult {
        for (version, (text, read)) in (1..).zip(OF_EVERY_VERSION) {
            assert!(text.contains(&format!("\"version\": {version},")), "{text}");
            assert_eq!(Settings::from_json(text.as_bytes())?, read(changed()?));
        }
        Ok(())
    }

    #[test]
    fn a_file_that_does_not_say_whether_to_click_while_playing_has_it_click() -> TestResult {
        let text = CHANGED.replace(",\n    \"while_playing\": false", "");
        assert!(!text.contains("while_playing"));
        let mut settings = changed()?;
        settings.metronome.while_playing = true;
        assert_eq!(Settings::from_json(text.as_bytes())?, settings);
        Ok(())
    }

    #[test]
    fn a_file_has_every_setting_by_its_name() -> TestResult {
        assert_eq!(changed()?.to_json()?, CHANGED);
        assert_eq!(Settings::from_json(CHANGED.as_bytes())?, changed()?);
        Ok(())
    }

    #[test]
    fn every_choice_comes_back_as_it_was() -> TestResult {
        for sound in ClickSound::ALL {
            for count_in in CountIn::ALL {
                let mut settings = changed()?;
                settings.metronome.sound = sound;
                settings.metronome.count_in = count_in;
                let text = settings.to_json()?;
                assert_eq!(Settings::from_json(text.as_bytes())?, settings);
            }
        }
        Ok(())
    }

    #[test]
    fn a_file_with_something_wrong_says_what() {
        let next = VERSION + 1;
        let this = format!("\"version\": {VERSION}");
        let later = format!("\"version\": {next}");
        let is_later = format!("is of version {next}");
        let with_more = format!("{later}, \"nonsense\": 3");
        for (from, to, problem) in [
            (this.as_str(), later.as_str(), is_later.as_str()),
            (&this, "\"version\": 0", "is of version 0"),
            // With a setting that only the later version knows.
            (&this, &with_more, &is_later),
            ("35", "101", "volume cannot be 101"),
            ("7", "0", "beats_per_bar cannot be 0"),
            ("7", "17", "beats_per_bar cannot be 17"),
            ("wood_block", "gong", "unknown variant `gong`"),
            ("two_bars", "ages", "unknown variant `ages`"),
            ("\"on\"", "\"off\"", "unknown field `off`"),
            ("\"metronome\"", "\"nonsense\"", "unknown field `nonsense`"),
            ("{", "", "is broken"),
        ] {
            let text = CHANGED.replacen(from, to, 1);
            let read = Settings::from_json(text.as_bytes()).map_err(|error| error.to_string());
            assert!(
                read.as_ref().is_err_and(|error| error.contains(problem)),
                "{to}: {read:?}"
            );
        }
    }

    #[test]
    fn what_is_kept_is_there_at_the_next_launch() -> TestResult {
        let folder = tempfile::tempdir()?;
        // The folder is made with the first file in it. The name is in the README too.
        let path = folder.path().join("new").join("settings.json");
        assert_eq!(path.file_name(), Some(FILE_NAME.as_ref()));
        let (settings, mut file, problem) = SettingsFile::open(Some(path.clone()));
        assert_eq!(settings, Settings::default());
        assert!(problem.is_none());
        // Nothing was changed, so there is nothing to keep.
        file.keep(settings);
        assert!(!path.exists());
        file.keep(changed()?);
        let (settings, mut file, problem) = SettingsFile::open(Some(path.clone()));
        assert_eq!(settings, changed()?);
        assert!(problem.is_none());
        // What another window wrote stays as long as nothing is changed here.
        std::fs::write(&path, "of another window")?;
        file.keep(settings);
        assert_eq!(std::fs::read_to_string(&path)?, "of another window");
        file.keep(Settings::default());
        assert!(file.problem().is_some());
        assert_eq!(std::fs::read_to_string(&path)?, "of another window");
        std::fs::write(&path, changed()?.to_json()?)?;
        file.keep_now(Settings::default());
        assert!(file.problem().is_none());
        assert_eq!(SettingsFile::open(Some(path)).0, Settings::default());
        Ok(())
    }

    #[test]
    fn a_file_that_cannot_be_read_is_left_alone() -> TestResult {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join(FILE_NAME);
        let long = " ".repeat(usize::try_from(MAX_BYTES)? + 1);
        for (text, expected) in [("nonsense", "is broken"), (&long, "too big")] {
            std::fs::write(&path, text)?;
            let (settings, mut file, problem) = SettingsFile::open(Some(path.clone()));
            assert_eq!(settings, Settings::default());
            let problem = problem.ok_or("no problem")?.to_string();
            assert!(problem.contains(expected), "{problem}");
            file.keep(changed()?);
            assert_eq!(std::fs::read_to_string(&path)?, text);
        }
        Ok(())
    }

    #[test]
    fn what_was_refused_is_tried_again_when_it_changes_or_has_to_be_kept_now() -> TestResult {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join(FILE_NAME);
        let (first, mut file, _) = SettingsFile::open(Some(path.clone()));
        // A folder is where the file is to go.
        std::fs::create_dir(&path)?;
        file.keep(changed()?);
        assert!(matches!(
            file.problem(),
            Some(SettingsError::Read(ReadError::NotAFile))
        ));
        // Back at what is kept there is nothing to write, so nothing is wrong.
        file.keep(first);
        assert!(file.problem().is_none());
        file.keep(changed()?);
        std::fs::remove_dir(&path)?;
        file.keep(changed()?);
        assert!(!path.exists());
        assert!(file.problem().is_some());
        file.keep_now(changed()?);
        assert!(file.problem().is_none());
        assert_eq!(SettingsFile::open(Some(path.clone())).0, changed()?);
        // Now those are in the file, and the first ones are news.
        file.keep(first);
        assert_eq!(SettingsFile::open(Some(path)).0, first);
        Ok(())
    }

    #[test]
    fn a_file_that_is_there_and_cannot_be_read_is_no_first_launch() -> TestResult {
        let folder = tempfile::tempdir()?;
        // A file is where its folder should be, so the system refuses to look.
        let no_folder = folder.path().join("a file");
        std::fs::write(&no_folder, "")?;
        let (settings, _, problem) = SettingsFile::open(Some(no_folder.join(FILE_NAME)));
        assert_eq!(settings, Settings::default());
        assert!(
            matches!(problem, Some(SettingsError::Read(ReadError::Io(_)))),
            "{problem:?}"
        );
        Ok(())
    }

    /// Whoever has the old file open still has all of it: a full disk or a crash in the
    /// middle of writing leaves it whole.
    #[test]
    fn the_old_file_is_replaced_and_not_written_over() -> TestResult {
        let folder = tempfile::tempdir()?;
        let path = folder.path().join(FILE_NAME);
        std::fs::write(&path, CHANGED)?;
        let mut old = std::fs::File::open(&path)?;
        SettingsFile::open(Some(path)).1.keep(Settings::default());
        assert_eq!(std::io::read_to_string(&mut old)?, CHANGED);
        Ok(())
    }

    #[test]
    fn without_a_folder_nothing_is_kept_and_nothing_is_wrong() -> TestResult {
        let (settings, mut file, problem) = SettingsFile::open(None);
        assert_eq!(settings, Settings::default());
        assert!(problem.is_none());
        file.keep(changed()?);
        Ok(())
    }
}
