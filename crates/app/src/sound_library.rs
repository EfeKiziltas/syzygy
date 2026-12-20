//! A cache of ready-to-play sounds, so each is made or read only once.
//!
//! Synthesising a cymbal or decoding a WAV file takes a moment, and the
//! sounds are needed again every time the pattern changes. This module is
//! plain logic, with no drawing and no audio device, so it can be tested alone.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use drumapp_audio::{Sound, VARIANTS, decode_wav, synthesise};
use drumapp_engine::Instrument;

use crate::files::{ReadError, display_name, read_limited};
use crate::model::{SoundChoice, TrackRow};

/// The biggest WAV file that is read, in bytes (50 MB).
///
/// The audio crate only keeps the first ten seconds, but the whole file would
/// be read into memory first, so a huge file is refused before that.
pub const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

/// Built-in sounds are identified by instrument, variant and sample rate.
type BuiltinKey = (Instrument, usize, u32);
/// Loaded files are identified by path and sample rate.
type FileKey = (PathBuf, u32);

/// Hands out [`Sound`]s, remembering the ones it has already made.
///
/// A repeated request returns the very same `Arc`. That matters beyond speed:
/// the audio thread lets a ringing sound finish only if its track still has
/// the same buffer after a pattern edit.
#[derive(Default)]
pub struct SoundLibrary {
    builtin: HashMap<BuiltinKey, Sound>,
    files: HashMap<FileKey, Sound>,
}

impl SoundLibrary {
    /// An empty library.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// One of an instrument's built-in sounds at `sample_rate`.
    ///
    /// `variant` is clamped to the last built-in sound.
    pub fn builtin(&mut self, instrument: Instrument, variant: usize, sample_rate: u32) -> Sound {
        let variant = variant.min(VARIANTS - 1);
        Arc::clone(
            self.builtin
                .entry((instrument, variant, sample_rate))
                .or_insert_with(|| Arc::from(synthesise(instrument, variant, sample_rate))),
        )
    }

    /// The sound a row plays, at `sample_rate`.
    ///
    /// # Errors
    ///
    /// For a custom sound, returns a sentence for the status line when the
    /// file is missing, unreadable, bigger than [`MAX_FILE_BYTES`] or not a
    /// usable WAV file. A failure is not remembered, so fixing the file and
    /// trying again works.
    pub fn sound_for(&mut self, row: &TrackRow, sample_rate: u32) -> Result<Sound, String> {
        match &row.sound {
            SoundChoice::Builtin(variant) => {
                Ok(self.builtin(row.instrument, *variant, sample_rate))
            }
            SoundChoice::Custom(path) => self.file(path, sample_rate),
        }
    }

    /// Forgets a loaded file, so the next request reads it from disk again.
    ///
    /// Used when the user picks a file again, which usually means it changed.
    pub fn forget(&mut self, path: &Path) {
        self.files.retain(|(cached, _), _| cached != path);
    }

    /// Drops every cached file that no row uses any more.
    ///
    /// Without this the cache only grew: each WAV is up to 10 seconds of
    /// audio (about 2 MB), and opening pattern files that name different
    /// sounds, or picking many files, kept every one of them for the whole
    /// session. Built-in sounds are few (instrument, variant, sample rate) and stay.
    pub fn retain_used(&mut self, rows: &[TrackRow]) {
        self.files.retain(|(cached, _), _| {
            rows.iter()
                .any(|row| matches!(&row.sound, SoundChoice::Custom(path) if path == cached))
        });
    }

    /// How many decoded files are cached (one per file and sample rate).
    #[must_use]
    pub fn cached_files(&self) -> usize {
        self.files.len()
    }

    /// Reads, checks and decodes the WAV file at `path`.
    fn file(&mut self, path: &Path, sample_rate: u32) -> Result<Sound, String> {
        let key = (path.to_path_buf(), sample_rate);
        if let Some(sound) = self.files.get(&key) {
            return Ok(Arc::clone(sound));
        }
        let name = display_name(path);
        // Not `std::fs::read`: the path may come from a pattern file and name a
        // device or a pipe, which would never end or never open.
        let bytes = read_limited(path, MAX_FILE_BYTES).map_err(|error| match error {
            ReadError::TooBig { size, .. } => format!(
                "{name} is too big ({} MB); the limit is {} MB",
                size / (1024 * 1024),
                MAX_FILE_BYTES / (1024 * 1024)
            ),
            other => format!("could not read {name}: {other}"),
        })?;
        let decoded = decode_wav(&bytes, sample_rate)
            .map_err(|error| format!("could not use {name}: {error}"))?;
        let sound: Sound = Arc::from(decoded);
        self.files.insert(key, Arc::clone(&sound));
        Ok(sound)
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use hound::{SampleFormat, WavSpec, WavWriter};

    use super::*;
    use crate::model::StepChoice;

    type TestResult = Result<(), Box<dyn Error>>;

    /// A short mono 16-bit WAV file at 22,050 Hz in `directory`.
    fn write_wav(directory: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path = directory.join(name);
        let spec = WavSpec {
            channels: 1,
            sample_rate: 22_050,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(&path, spec)?;
        for sample in [0_i16, 8_000, -8_000, 16_000] {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(path)
    }

    fn row_with(sound: SoundChoice) -> Result<TrackRow, Box<dyn Error>> {
        let mut row = TrackRow::from_notation(Instrument::Snare, "X", StepChoice::Quarter)
            .ok_or("bad notation")?;
        row.sound = sound;
        Ok(row)
    }

    #[test]
    fn a_builtin_sound_is_made_once() -> TestResult {
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Builtin(1))?;
        let first = library.sound_for(&row, 48_000)?;
        let second = library.sound_for(&row, 48_000)?;
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(&*first, synthesise(Instrument::Snare, 1, 48_000).as_slice());
        Ok(())
    }

    #[test]
    fn rate_variant_and_instrument_each_make_a_new_sound() {
        let mut library = SoundLibrary::new();
        let base = library.builtin(Instrument::Kick, 0, 48_000);
        assert!(!Arc::ptr_eq(
            &base,
            &library.builtin(Instrument::Kick, 0, 44_100)
        ));
        assert!(!Arc::ptr_eq(
            &base,
            &library.builtin(Instrument::Kick, 1, 48_000)
        ));
        assert!(!Arc::ptr_eq(
            &base,
            &library.builtin(Instrument::Snare, 0, 48_000)
        ));
        // A variant that is too big shares the last one.
        let last = library.builtin(Instrument::Kick, VARIANTS - 1, 48_000);
        assert!(Arc::ptr_eq(
            &last,
            &library.builtin(Instrument::Kick, 50, 48_000)
        ));
    }

    #[test]
    fn a_file_is_read_once_and_resampled() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Custom(path.clone()))?;
        let first = library.sound_for(&row, 44_100)?;
        let second = library.sound_for(&row, 44_100)?;
        assert!(Arc::ptr_eq(&first, &second));
        // 4 samples at 22,050 Hz become about 8 at 44,100 Hz.
        assert!(first.len().abs_diff(8) <= 1, "{}", first.len());

        // Another rate is another sound.
        let other = library.sound_for(&row, 48_000)?;
        assert!(!Arc::ptr_eq(&first, &other));

        // Forgetting makes the next request read the file again.
        library.forget(&path);
        let again = library.sound_for(&row, 44_100)?;
        assert!(!Arc::ptr_eq(&first, &again));
        assert_eq!(first, again);
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_error() -> TestResult {
        let directory = tempfile::tempdir()?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Custom(directory.path().join("nothing.wav")))?;
        match library.sound_for(&row, 48_000) {
            Err(message) => assert!(
                message.starts_with("could not read nothing.wav"),
                "{message}"
            ),
            Ok(_) => return Err("a missing file loaded".into()),
        }
        Ok(())
    }

    #[test]
    fn a_file_that_is_not_a_wav_is_an_error() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("notes.wav");
        std::fs::write(&path, b"just some text")?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Custom(path))?;
        match library.sound_for(&row, 48_000) {
            Err(message) => assert!(message.starts_with("could not use notes.wav"), "{message}"),
            Ok(_) => return Err("garbage loaded".into()),
        }
        Ok(())
    }

    #[test]
    fn a_file_over_the_size_cap_is_refused_before_it_is_read() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("huge.wav");
        // A sparse file: it claims to be one byte over the cap without using the disk.
        let file = std::fs::File::create(&path)?;
        file.set_len(MAX_FILE_BYTES + 1)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Custom(path))?;
        match library.sound_for(&row, 48_000) {
            Err(message) => {
                assert!(message.contains("huge.wav is too big"), "{message}");
                assert!(message.contains("50 MB"), "{message}");
            }
            Ok(_) => return Err("a huge file loaded".into()),
        }
        Ok(())
    }

    #[test]
    fn a_file_at_the_size_cap_is_read() -> TestResult {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("edge.wav");
        let file = std::fs::File::create(&path)?;
        file.set_len(MAX_FILE_BYTES)?;
        let mut library = SoundLibrary::new();
        let row = row_with(SoundChoice::Custom(path))?;
        // It is read and then rejected for not being a WAV file, not for its size.
        match library.sound_for(&row, 48_000) {
            Err(message) => assert!(message.starts_with("could not use edge.wav"), "{message}"),
            Ok(_) => return Err("zeros loaded as a sound".into()),
        }
        Ok(())
    }
}
