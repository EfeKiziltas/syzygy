//! Saving and loading patterns as human-readable JSON.
//!
//! The file format is described by private "DTO" types (plain data shaped
//! like the file), so the engine and the [`Model`] stay free of serde. Loading
//! checks everything, so a [`Model`] that comes out of this module is always valid.
//!
//! ```json
//! {
//!   "version": 1,
//!   "bpm": 100,
//!   "eq": { "low": 0, "mid": 0, "high": 0 },
//!   "volume": 100,
//!   "tracks": [
//!     {
//!       "instrument": "kick",
//!       "cell": "X...",
//!       "step": "sixteenth",
//!       "own_bpm": null,
//!       "sound": { "builtin": 0 },
//!       "volume": 100,
//!       "eq": { "low": 0, "mid": 0, "high": 0 }
//!     }
//!   ]
//! }
//! ```
//!
//! A track's `"sound"` is `{ "builtin": 1 }` (a number from 0 to 2) or
//! `{ "file": "/path/to/sound.wav" }`. Files from before sounds existed have
//! no `"sound"` and get `{ "builtin": 0 }`, so they still load.
//!
//! The optional `"eq"` holds the master equalizer in whole decibels, each from
//! -12 to 12, and the optional `"volume"` the master volume from 0 to 100.
//! A track has the same two optional fields for its own channel strip. Files
//! without them load with a flat equalizer and full volume.

use std::path::{Path, PathBuf};

use drumapp_audio::{MAX_TRACKS, VARIANTS};
use drumapp_engine::{Cell, Instrument, Tempo};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use drumapp::files::{ReadError, read_limited};
use drumapp::model::{
    EqChoice, MAX_CELL_LEN, Model, SoundChoice, StepChoice, StripChoice, TrackRow,
};

/// The only file format version this app can read and write.
const FORMAT_VERSION: u32 = 1;

/// The biggest pattern file that is read, in bytes. A full 16-track pattern is
/// about 4 KB, so 1 MiB is far more than any real file needs.
pub const MAX_PATTERN_BYTES: u64 = 1024 * 1024;
/// The range of a tuplet's two numbers.
const TUPLET_RANGE: std::ops::RangeInclusive<u64> = 1..=32;
/// The tempo range, as the file may state it.
const BPM_RANGE: std::ops::RangeInclusive<u16> = Tempo::MIN_BPM..=Tempo::MAX_BPM;

/// Reasons a pattern cannot be saved or loaded.
#[derive(Debug, Error)]
pub enum StorageError {
    /// The file says it uses a format version this app does not know.
    #[error("unsupported file version {0}")]
    UnsupportedVersion(u32),
    /// The file is well-formed JSON but describes an impossible pattern.
    #[error("invalid pattern: {0}")]
    Invalid(String),
    /// The text is not JSON of the expected shape.
    #[error("not a drumapp pattern file: {0}")]
    Json(#[from] serde_json::Error),
    /// The file could not be read or written.
    #[error("could not access the file: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not read the file: {0}")]
    Unreadable(ReadError),
    #[error("the file is not text (UTF-8)")]
    NotText,
}

/// The whole file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDto {
    version: u32,
    bpm: u16,
    /// Left out in files from before the equalizer existed.
    #[serde(default)]
    eq: EqDto,
    /// The master volume; left out in files from before volumes existed.
    #[serde(default = "full_volume")]
    volume: i64,
    tracks: Vec<TrackDto>,
}

/// The volume of a file that has none: full.
fn full_volume() -> i64 {
    i64::from(StripChoice::MAX_VOLUME)
}

/// The equalizer in the file: whole decibels per band.
#[derive(Serialize, Deserialize, Clone, Copy, Default)]
#[serde(deny_unknown_fields)]
struct EqDto {
    /// A missing band is flat.
    #[serde(default)]
    low: i64,
    #[serde(default)]
    mid: i64,
    #[serde(default)]
    high: i64,
}

impl From<EqChoice> for EqDto {
    fn from(eq: EqChoice) -> Self {
        Self {
            low: i64::from(eq.low),
            mid: i64::from(eq.mid),
            high: i64::from(eq.high),
        }
    }
}

/// Checks the equalizer from the file and turns it into the model's choice.
fn eq_choice(eq: EqDto) -> Result<EqChoice, String> {
    let band = |name: &str, db: i64| {
        i8::try_from(db)
            .ok()
            .filter(|db| EqChoice::RANGE.contains(db))
            .ok_or_else(|| {
                format!(
                    "equalizer {name} {db} dB is not between {} and {} dB",
                    EqChoice::RANGE.start(),
                    EqChoice::RANGE.end()
                )
            })
    };
    Ok(EqChoice {
        low: band("low", eq.low)?,
        mid: band("mid", eq.mid)?,
        high: band("high", eq.high)?,
    })
}

/// Checks the volume and equalizer from the file and turns them into the model's choice.
///
/// `owner` says whose strip it is, for the message: "master" or "track".
fn strip_choice(owner: &str, volume: i64, eq: EqDto) -> Result<StripChoice, String> {
    let volume = u8::try_from(volume)
        .ok()
        .filter(|volume| StripChoice::VOLUME_RANGE.contains(volume))
        .ok_or_else(|| {
            format!(
                "{owner} volume {volume} is not between {} and {}",
                StripChoice::VOLUME_RANGE.start(),
                StripChoice::VOLUME_RANGE.end()
            )
        })?;
    Ok(StripChoice {
        volume,
        eq: eq_choice(eq)?,
    })
}

/// One track in the file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrackDto {
    instrument: InstrumentDto,
    cell: String,
    step: StepDto,
    /// Left out or `null` when the track follows the master tempo.
    #[serde(default)]
    own_bpm: Option<u16>,
    /// Left out in files from before sounds existed.
    #[serde(default)]
    sound: SoundDto,
    /// Left out in files from before track volumes existed.
    #[serde(default = "full_volume")]
    volume: i64,
    /// Left out in files from before track equalizers existed.
    #[serde(default)]
    eq: EqDto,
}

/// A track's sound in the file: `{ "builtin": 1 }` or `{ "file": "/a/b.wav" }`.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SoundDto {
    Builtin(usize),
    File(PathBuf),
}

impl Default for SoundDto {
    fn default() -> Self {
        Self::Builtin(0)
    }
}

impl From<&SoundChoice> for SoundDto {
    fn from(sound: &SoundChoice) -> Self {
        match sound {
            SoundChoice::Builtin(variant) => Self::Builtin(*variant),
            SoundChoice::Custom(path) => Self::File(path.clone()),
        }
    }
}

/// Checks a sound from the file and turns it into the model's choice.
fn sound_choice(sound: &SoundDto) -> Result<SoundChoice, String> {
    match sound {
        SoundDto::Builtin(variant) if *variant < VARIANTS => Ok(SoundChoice::Builtin(*variant)),
        SoundDto::Builtin(variant) => Err(format!(
            "built-in sound {variant} is not between 0 and {}",
            VARIANTS - 1
        )),
        SoundDto::File(path) => Ok(SoundChoice::Custom(path.clone())),
    }
}

/// An instrument's name in the file.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum InstrumentDto {
    Kick,
    Snare,
    HiHat,
    Ride,
    RideBell,
}

/// A step duration in the file.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum StepDto {
    Quarter,
    Eighth,
    EighthTriplet,
    Sixteenth,
    Tuplet { strokes: u64, beats: u64 },
}

impl From<Instrument> for InstrumentDto {
    fn from(instrument: Instrument) -> Self {
        match instrument {
            Instrument::Kick => Self::Kick,
            Instrument::Snare => Self::Snare,
            Instrument::HiHat => Self::HiHat,
            Instrument::Ride => Self::Ride,
            Instrument::RideBell => Self::RideBell,
        }
    }
}

impl From<InstrumentDto> for Instrument {
    fn from(instrument: InstrumentDto) -> Self {
        match instrument {
            InstrumentDto::Kick => Self::Kick,
            InstrumentDto::Snare => Self::Snare,
            InstrumentDto::HiHat => Self::HiHat,
            InstrumentDto::Ride => Self::Ride,
            InstrumentDto::RideBell => Self::RideBell,
        }
    }
}

impl From<StepChoice> for StepDto {
    fn from(step: StepChoice) -> Self {
        match step {
            StepChoice::Quarter => Self::Quarter,
            StepChoice::Eighth => Self::Eighth,
            StepChoice::EighthTriplet => Self::EighthTriplet,
            StepChoice::Sixteenth => Self::Sixteenth,
            StepChoice::Tuplet { strokes, beats } => Self::Tuplet { strokes, beats },
        }
    }
}

/// Checks a step from the file and turns it into the model's choice.
fn step_choice(step: StepDto) -> Result<StepChoice, String> {
    Ok(match step {
        StepDto::Quarter => StepChoice::Quarter,
        StepDto::Eighth => StepChoice::Eighth,
        StepDto::EighthTriplet => StepChoice::EighthTriplet,
        StepDto::Sixteenth => StepChoice::Sixteenth,
        StepDto::Tuplet { strokes, beats } => {
            if !TUPLET_RANGE.contains(&strokes) || !TUPLET_RANGE.contains(&beats) {
                return Err(format!(
                    "tuplet numbers must be between {} and {}",
                    TUPLET_RANGE.start(),
                    TUPLET_RANGE.end()
                ));
            }
            StepChoice::Tuplet { strokes, beats }
        }
    })
}

/// Checks one track from the file and builds the model row for it.
fn row_from_dto(dto: &TrackDto) -> Result<TrackRow, String> {
    let cell: Cell = dto.cell.parse().map_err(|error| format!("{error}"))?;
    if cell.len().get() > MAX_CELL_LEN {
        return Err(format!("the cell has more than {MAX_CELL_LEN} steps"));
    }
    if let Some(bpm) = dto.own_bpm
        && !BPM_RANGE.contains(&bpm)
    {
        return Err(format!(
            "own tempo {bpm} is not between {} and {} BPM",
            BPM_RANGE.start(),
            BPM_RANGE.end()
        ));
    }
    let step = step_choice(dto.step)?;
    // The text was parsed above, so this builds the row the same way the editor does.
    let mut row = TrackRow::from_notation(dto.instrument.into(), &cell.to_string(), step)
        .ok_or("the cell could not be read")?;
    row.own_bpm = dto.own_bpm;
    row.sound = sound_choice(&dto.sound)?;
    row.strip = strip_choice("track", dto.volume, dto.eq)?;
    Ok(row)
}

/// Writes `model` as pretty-printed JSON that ends with a newline.
///
/// # Errors
///
/// Returns [`StorageError::Json`] if serialisation fails, which plain data
/// like this does not do in practice.
pub fn to_json(model: &Model) -> Result<String, StorageError> {
    let file = FileDto {
        version: FORMAT_VERSION,
        bpm: model.bpm,
        eq: model.master.eq.into(),
        volume: i64::from(model.master.volume),
        tracks: model
            .rows
            .iter()
            .map(|row| TrackDto {
                instrument: row.instrument.into(),
                // The cell, not the text field, which may hold unfinished typing.
                cell: row.cell.to_string(),
                step: row.step.into(),
                own_bpm: row.own_bpm,
                sound: (&row.sound).into(),
                volume: i64::from(row.strip.volume),
                eq: row.strip.eq.into(),
            })
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&file)?;
    text.push('\n');
    Ok(text)
}

/// Reads a model from JSON text and checks it completely.
///
/// # Errors
///
/// Returns [`StorageError::Json`] for text that is not a pattern file,
/// [`StorageError::UnsupportedVersion`] for a version other than 1, and
/// [`StorageError::Invalid`] (naming the track, counted from 1) for a tempo,
/// equalizer band outside -12 to 12 dB, volume outside 0 to 100, track count, cell, tuplet or built-in sound number that is out of range.
pub fn from_json(text: &str) -> Result<Model, StorageError> {
    /// Just the version, so a newer file is reported as such instead of as unknown fields.
    #[derive(Deserialize)]
    struct Probe {
        version: u32,
    }
    let probe: Probe = serde_json::from_str(text)?;
    if probe.version != FORMAT_VERSION {
        return Err(StorageError::UnsupportedVersion(probe.version));
    }
    let file: FileDto = serde_json::from_str(text)?;
    if !BPM_RANGE.contains(&file.bpm) {
        return Err(StorageError::Invalid(format!(
            "tempo {} is not between {} and {} BPM",
            file.bpm,
            BPM_RANGE.start(),
            BPM_RANGE.end()
        )));
    }
    let master = strip_choice("master", file.volume, file.eq).map_err(StorageError::Invalid)?;
    if file.tracks.len() > MAX_TRACKS {
        return Err(StorageError::Invalid(format!(
            "there are more than {MAX_TRACKS} tracks"
        )));
    }
    let rows = file
        .tracks
        .iter()
        .enumerate()
        .map(|(index, dto)| {
            row_from_dto(dto)
                .map_err(|problem| StorageError::Invalid(format!("track {}: {problem}", index + 1)))
        })
        .collect::<Result<_, _>>()?;
    Ok(Model {
        rows,
        bpm: file.bpm,
        master,
    })
}

/// Saves `model` to the file at `path`, replacing it if it exists.
///
/// # Errors
///
/// Returns [`StorageError::Io`] if the file cannot be written, or any error of [`to_json`].
pub fn save(path: &Path, model: &Model) -> Result<(), StorageError> {
    std::fs::write(path, to_json(model)?)?;
    Ok(())
}

/// Loads a model from the file at `path`.
///
/// # Errors
///
/// Returns [`StorageError::Io`] if the file cannot be opened,
/// [`StorageError::Unreadable`] if it is not a regular file or is bigger than
/// [`MAX_PATTERN_BYTES`], [`StorageError::NotText`] if it is not UTF-8, or any
/// error of [`from_json`].
pub fn load(path: &Path) -> Result<Model, StorageError> {
    // Not `read_to_string`: a pattern is a few kilobytes, so anything bigger,
    // endless (`/dev/zero`) or blocking (a pipe) is refused before it is read.
    let bytes = read_limited(path, MAX_PATTERN_BYTES).map_err(|error| match error {
        ReadError::Io(error) => StorageError::Io(error),
        other => StorageError::Unreadable(other),
    })?;
    let text = String::from_utf8(bytes).map_err(|_| StorageError::NotText)?;
    from_json(&text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;
    use std::io::ErrorKind;

    /// A one-track file with `track` as the track's JSON and `bpm` as the master tempo.
    fn file_with(bpm: u32, track: &str) -> String {
        format!(r#"{{ "version": 1, "bpm": {bpm}, "tracks": [ {track} ] }}"#)
    }

    /// A track line that is valid except for the pieces passed in.
    fn track(cell: &str, step: &str, own_bpm: &str) -> String {
        format!(
            r#"{{ "instrument": "kick", "cell": "{cell}", "step": {step}, "own_bpm": {own_bpm} }}"#
        )
    }

    /// The message of the `Invalid` error that loading `text` gives.
    fn invalid_message(text: &str) -> Result<String, Box<dyn Error>> {
        let error = from_json(text).err().ok_or("it loaded")?;
        assert!(matches!(error, StorageError::Invalid(_)), "{error:?}");
        Ok(error.to_string().replacen("invalid pattern: ", "", 1))
    }

    fn tuplet_model() -> Result<Model, Box<dyn Error>> {
        let kick = TrackRow::from_notation(Instrument::Kick, "X...", StepChoice::Sixteenth)
            .ok_or("bad notation")?;
        let mut bell = TrackRow::from_notation(
            Instrument::RideBell,
            "X.xx.",
            StepChoice::Tuplet {
                strokes: 5,
                beats: 4,
            },
        )
        .ok_or("bad notation")?;
        bell.own_bpm = Some(133);
        bell.sound = SoundChoice::Custom(PathBuf::from("/sounds/bell.wav"));
        bell.strip = StripChoice::new(25, EqChoice::new(2, -5, 12));
        Ok(Model {
            rows: vec![kick, bell],
            bpm: 90,
            master: StripChoice::new(70, EqChoice::new(-3, 0, 6)),
        })
    }

    #[test]
    fn the_default_model_round_trips() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        assert_eq!(from_json(&to_json(&model)?)?, model);
        Ok(())
    }

    #[test]
    fn a_tuplet_row_with_its_own_tempo_round_trips() -> Result<(), Box<dyn Error>> {
        let model = tuplet_model()?;
        assert_eq!(from_json(&to_json(&model)?)?, model);
        Ok(())
    }

    #[test]
    fn the_file_format_is_pinned() -> Result<(), Box<dyn Error>> {
        let expected = r#"{
  "version": 1,
  "bpm": 90,
  "eq": {
    "low": -3,
    "mid": 0,
    "high": 6
  },
  "volume": 70,
  "tracks": [
    {
      "instrument": "kick",
      "cell": "X...",
      "step": "sixteenth",
      "own_bpm": null,
      "sound": {
        "builtin": 0
      },
      "volume": 100,
      "eq": {
        "low": 0,
        "mid": 0,
        "high": 0
      }
    },
    {
      "instrument": "ride_bell",
      "cell": "X.xx.",
      "step": {
        "tuplet": {
          "strokes": 5,
          "beats": 4
        }
      },
      "own_bpm": 133,
      "sound": {
        "file": "/sounds/bell.wav"
      },
      "volume": 25,
      "eq": {
        "low": 2,
        "mid": -5,
        "high": 12
      }
    }
  ]
}
"#;
        assert_eq!(to_json(&tuplet_model()?)?, expected);
        Ok(())
    }

    #[test]
    fn every_instrument_and_step_name_loads() -> Result<(), Box<dyn Error>> {
        let names = ["kick", "snare", "hi_hat", "ride", "ride_bell"];
        let steps = ["quarter", "eighth", "eighth_triplet", "sixteenth"];
        for (name, step) in names.iter().zip(steps.iter().cycle()) {
            let text = file_with(
                100,
                &format!(
                    r#"{{ "instrument": "{name}", "cell": "X", "step": "{step}", "own_bpm": null }}"#
                ),
            );
            from_json(&text)?;
        }
        Ok(())
    }

    #[test]
    fn a_missing_own_bpm_means_none() -> Result<(), Box<dyn Error>> {
        let text = file_with(
            100,
            r#"{ "instrument": "snare", "cell": "X.", "step": "eighth" }"#,
        );
        let model = from_json(&text)?;
        assert_eq!(model.rows.first().ok_or("no row")?.own_bpm, None);
        Ok(())
    }

    #[test]
    fn a_file_without_sounds_gets_the_first_builtin() -> Result<(), Box<dyn Error>> {
        // The shape of a file saved before sounds existed.
        let text = file_with(100, &track("X", r#""eighth""#, "null"));
        assert!(!text.contains("sound"));
        let model = from_json(&text)?;
        assert_eq!(
            model.rows.first().ok_or("no row")?.sound,
            SoundChoice::Builtin(0)
        );
        Ok(())
    }

    #[test]
    fn builtin_and_file_sounds_round_trip() -> Result<(), Box<dyn Error>> {
        let mut model = tuplet_model()?;
        model.rows.first_mut().ok_or("no row")?.sound = SoundChoice::Builtin(VARIANTS - 1);
        let text = to_json(&model)?;
        assert!(text.contains(r#""builtin": 2"#), "{text}");
        assert_eq!(from_json(&text)?, model);
        Ok(())
    }

    /// A track line with the given `"sound"` JSON.
    fn with_sound(sound: &str) -> String {
        format!(r#"{{ "instrument": "kick", "cell": "X", "step": "eighth", "sound": {sound} }}"#)
    }

    #[test]
    fn a_builtin_sound_number_out_of_range_names_the_track() -> Result<(), Box<dyn Error>> {
        let message = invalid_message(&file_with(100, &with_sound(r#"{ "builtin": 3 }"#)))?;
        assert!(message.starts_with("track 1:"), "{message}");
        assert!(message.contains("built-in sound 3"), "{message}");
        // The last valid number loads.
        from_json(&file_with(100, &with_sound(r#"{ "builtin": 2 }"#)))?;
        Ok(())
    }

    #[test]
    fn malformed_sounds_are_refused() {
        for sound in [
            r#"{ "builtin": -1 }"#,
            r#"{ "builtin": "deep" }"#,
            r#"{ "wave": "/a.wav" }"#,
            r#"{ "file": 7 }"#,
            r#"{ "builtin": 1, "file": "/a.wav" }"#,
            r#""deep""#,
        ] {
            assert!(
                matches!(
                    from_json(&file_with(100, &with_sound(sound))),
                    Err(StorageError::Json(_))
                ),
                "{sound}"
            );
        }
    }

    #[test]
    fn a_loaded_row_is_consistent() -> Result<(), Box<dyn Error>> {
        let model = from_json(&file_with(100, &track("X.x", r#""eighth""#, "null")))?;
        let row = model.rows.first().ok_or("no row")?;
        assert_eq!(row.notation, "X.x");
        assert_eq!(row.notation_error, None);
        Ok(())
    }

    #[test]
    fn an_unknown_version_is_refused() {
        let text = r#"{ "version": 2, "something": "new" }"#;
        assert!(matches!(
            from_json(text),
            Err(StorageError::UnsupportedVersion(2))
        ));
    }

    #[test]
    fn a_tempo_out_of_range_is_refused() -> Result<(), Box<dyn Error>> {
        let message = invalid_message(&file_with(401, &track("X", r#""eighth""#, "null")))?;
        assert!(message.contains("401"), "{message}");
        let message = invalid_message(&file_with(19, &track("X", r#""eighth""#, "null")))?;
        assert!(message.contains("19"), "{message}");
        Ok(())
    }

    #[test]
    fn an_own_tempo_out_of_range_names_the_track() -> Result<(), Box<dyn Error>> {
        let text = format!(
            r#"{{ "version": 1, "bpm": 100, "tracks": [ {}, {} ] }}"#,
            track("X", r#""eighth""#, "null"),
            track("X", r#""eighth""#, "500"),
        );
        let message = invalid_message(&text)?;
        assert!(message.starts_with("track 2:"), "{message}");
        Ok(())
    }

    #[test]
    fn too_many_tracks_are_refused() -> Result<(), Box<dyn Error>> {
        let one = track("X", r#""eighth""#, "null");
        let tracks = vec![one; MAX_TRACKS + 1].join(",");
        let message = invalid_message(&file_with(100, &tracks))?;
        assert!(message.contains("more than"), "{message}");
        Ok(())
    }

    #[test]
    fn a_cell_that_is_too_long_is_refused() -> Result<(), Box<dyn Error>> {
        let long = "X".repeat(MAX_CELL_LEN + 1);
        let message = invalid_message(&file_with(100, &track(&long, r#""eighth""#, "null")))?;
        assert!(message.starts_with("track 1:"), "{message}");
        // The longest allowed cell still loads.
        let longest = "X".repeat(MAX_CELL_LEN);
        from_json(&file_with(100, &track(&longest, r#""eighth""#, "null")))?;
        Ok(())
    }

    #[test]
    fn an_unreadable_cell_is_refused() -> Result<(), Box<dyn Error>> {
        for cell in ["", "X?x"] {
            let message = invalid_message(&file_with(100, &track(cell, r#""eighth""#, "null")))?;
            assert!(message.starts_with("track 1:"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn tuplet_numbers_out_of_range_are_refused() -> Result<(), Box<dyn Error>> {
        for step in [
            r#"{ "tuplet": { "strokes": 0, "beats": 4 } }"#,
            r#"{ "tuplet": { "strokes": 5, "beats": 33 } }"#,
        ] {
            let message = invalid_message(&file_with(100, &track("X", step, "null")))?;
            assert!(message.starts_with("track 1:"), "{message}");
            assert!(message.contains("tuplet"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn unknown_fields_and_malformed_json_are_refused() {
        let extra = file_with(
            100,
            r#"{ "instrument": "kick", "cell": "X", "step": "eighth", "pitch": 3 }"#,
        );
        assert!(matches!(from_json(&extra), Err(StorageError::Json(_))));
        assert!(matches!(
            from_json("{ not json"),
            Err(StorageError::Json(_))
        ));
        let unknown_name = file_with(100, &track("X", r#""thirtysecond""#, "null"));
        assert!(matches!(
            from_json(&unknown_name),
            Err(StorageError::Json(_))
        ));
    }

    #[test]
    fn save_then_load_through_a_directory() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pattern.json");
        let model = tuplet_model()?;
        save(&path, &model)?;
        assert_eq!(load(&path)?, model);
        Ok(())
    }

    #[test]
    fn loading_a_missing_file_is_an_io_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let error = load(&directory.path().join("missing.json"))
            .err()
            .ok_or("it loaded")?;
        assert!(
            matches!(&error, StorageError::Io(io) if io.kind() == ErrorKind::NotFound),
            "{error:?}"
        );
        Ok(())
    }

    #[test]
    fn a_pattern_file_over_the_cap_is_refused_unread() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("huge.json");
        // A sparse file: it claims the size without using the disk.
        std::fs::File::create(&path)?.set_len(MAX_PATTERN_BYTES + 1)?;
        assert!(matches!(
            load(&path),
            Err(StorageError::Unreadable(ReadError::TooBig { .. }))
        ));
        Ok(())
    }

    /// `/dev/zero` is endless text of NUL characters; reading it whole never finished.
    #[test]
    fn an_endless_device_is_refused() {
        assert!(matches!(
            load(Path::new("/dev/zero")),
            Err(StorageError::Unreadable(ReadError::NotAFile))
        ));
    }

    #[test]
    fn a_file_that_is_not_utf8_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("binary.json");
        std::fs::write(&path, [0xff, 0xfe, 0x00])?;
        assert!(matches!(load(&path), Err(StorageError::NotText)));
        Ok(())
    }

    #[test]
    fn deeply_nested_json_is_an_error_not_a_stack_overflow() {
        let nested = format!(
            r#"{{"version": 1, "x": {}{}}}"#,
            "[".repeat(5_000),
            "]".repeat(5_000)
        );
        assert!(from_json(&nested).is_err());
    }

    #[test]
    fn a_file_without_an_equalizer_is_flat() -> Result<(), Box<dyn Error>> {
        let text = file_with(100, &track("X", r#""eighth""#, "null"));
        assert!(!text.contains("eq"));
        assert!(from_json(&text)?.master.eq.is_flat());
        Ok(())
    }

    #[test]
    fn a_partial_equalizer_fills_in_flat_bands() -> Result<(), Box<dyn Error>> {
        let text = r#"{ "version": 1, "bpm": 100, "eq": { "mid": 4 }, "tracks": [] }"#;
        assert_eq!(from_json(text)?.master.eq, EqChoice::new(0, 4, 0));
        Ok(())
    }

    #[test]
    fn the_equalizer_limits_load_but_beyond_them_is_refused() -> Result<(), Box<dyn Error>> {
        let with = |low: i64, high: i64| {
            format!(
                r#"{{ "version": 1, "bpm": 100, "eq": {{ "low": {low}, "mid": 0, "high": {high} }}, "tracks": [] }}"#
            )
        };
        assert_eq!(
            from_json(&with(-12, 12))?.master.eq,
            EqChoice::new(-12, 0, 12)
        );
        for text in [
            with(13, 0),
            with(0, -13),
            with(1_000, 0),
            with(0, -3_000_000_000),
        ] {
            let message = invalid_message(&text)?;
            assert!(message.contains("equalizer"), "{message}");
        }
        Ok(())
    }

    #[test]
    fn a_file_from_before_volumes_loads_at_full_volume_and_flat() -> Result<(), Box<dyn Error>> {
        // The format as it was when only the master had an equalizer.
        let text = r#"{
  "version": 1,
  "bpm": 90,
  "eq": { "low": -3, "mid": 0, "high": 6 },
  "tracks": [
    {
      "instrument": "kick",
      "cell": "X...",
      "step": "sixteenth",
      "own_bpm": null,
      "sound": { "builtin": 1 }
    }
  ]
}"#;
        let model = from_json(text)?;
        assert_eq!(model.master, StripChoice::new(100, EqChoice::new(-3, 0, 6)));
        let row = model.rows.first().ok_or("no track")?;
        assert_eq!(row.strip, StripChoice::default());
        assert!(row.strip.is_neutral());
        assert_eq!(row.sound, SoundChoice::Builtin(1));
        Ok(())
    }

    #[test]
    fn volumes_and_track_equalizers_load_and_are_checked() -> Result<(), Box<dyn Error>> {
        let track = |extra: &str| {
            format!(r#"{{ "instrument": "kick", "cell": "X", "step": "eighth", {extra} }}"#)
        };
        let with_track = |extra: &str| {
            format!(
                r#"{{ "version": 1, "bpm": 100, "tracks": [{}] }}"#,
                track(extra)
            )
        };
        let model = from_json(&with_track(r#""volume": 0, "eq": { "high": -12 }"#))?;
        let strip = model.rows.first().ok_or("no track")?.strip;
        assert_eq!(strip, StripChoice::new(0, EqChoice::new(0, 0, -12)));

        for (text, wanted) in [
            (with_track(r#""volume": 101"#), "track 1: track volume 101"),
            (with_track(r#""volume": -1"#), "track volume -1"),
            (
                with_track(r#""volume": 3000000000"#),
                "track volume 3000000000",
            ),
            (
                with_track(r#""eq": { "mid": 13 }"#),
                "track 1: equalizer mid 13",
            ),
            (
                r#"{ "version": 1, "bpm": 100, "volume": 101, "tracks": [] }"#.to_owned(),
                "master volume 101 is not between 0 and 100",
            ),
            (
                r#"{ "version": 1, "bpm": 100, "volume": -5, "tracks": [] }"#.to_owned(),
                "master volume -5",
            ),
        ] {
            let message = invalid_message(&text)?;
            assert!(message.contains(wanted), "{message}");
        }
        let full = r#"{ "version": 1, "bpm": 100, "volume": 100, "tracks": [] }"#;
        assert_eq!(from_json(full)?.master.volume, 100);
        Ok(())
    }

    /// What every model that `from_json` hands out must satisfy.
    fn assert_valid(model: &Model) -> Result<(), proptest::test_runner::TestCaseError> {
        use proptest::prop_assert;
        prop_assert!(BPM_RANGE.contains(&model.bpm));
        prop_assert!(model.rows.len() <= MAX_TRACKS);
        prop_assert!(StripChoice::VOLUME_RANGE.contains(&model.master.volume));
        for row in &model.rows {
            prop_assert!(StripChoice::VOLUME_RANGE.contains(&row.strip.volume));
            prop_assert!(row.cell.len().get() <= MAX_CELL_LEN);
            prop_assert!(row.own_bpm.is_none_or(|bpm| BPM_RANGE.contains(&bpm)));
            if let SoundChoice::Builtin(variant) = row.sound {
                prop_assert!(variant < VARIANTS);
            }
        }
        Ok(())
    }

    /// A valid file with several features in use, to mutate.
    fn valid_text() -> Result<String, Box<dyn Error>> {
        Ok(to_json(&tuplet_model()?)?)
    }

    /// Turns a helper's error into a failed property-test case.
    fn fail<T>(
        result: Result<T, Box<dyn Error>>,
    ) -> Result<T, proptest::test_runner::TestCaseError> {
        result.map_err(|error| proptest::test_runner::TestCaseError::fail(error.to_string()))
    }

    #[test]
    fn a_helper_error_fails_the_case() {
        assert!(fail::<()>(Err("boom".into())).is_err());
        assert!(fail(Ok(1)).is_ok());
    }

    /// A random valid channel strip.
    fn any_strip() -> impl proptest::strategy::Strategy<Value = StripChoice> {
        use proptest::prelude::Strategy;
        (0_u8..=100, -12_i8..=12, -12_i8..=12, -12_i8..=12).prop_map(|(volume, low, mid, high)| {
            StripChoice::new(volume, EqChoice::new(low, mid, high))
        })
    }

    /// A random valid row.
    fn any_row() -> impl proptest::strategy::Strategy<Value = TrackRow> {
        use proptest::prelude::{Just, Strategy, prop_oneof};
        let step = prop_oneof![
            Just(StepChoice::Quarter),
            Just(StepChoice::Eighth),
            Just(StepChoice::EighthTriplet),
            Just(StepChoice::Sixteenth),
            (1_u64..=32, 1_u64..=32)
                .prop_map(|(strokes, beats)| StepChoice::Tuplet { strokes, beats }),
        ];
        let sound = prop_oneof![
            (0..VARIANTS).prop_map(SoundChoice::Builtin),
            "[a-z/._ -]{1,20}".prop_map(|path| SoundChoice::Custom(PathBuf::from(path))),
        ];
        (
            0_usize..Instrument::ALL.len(),
            "[.gxX]{1,32}".prop_map(String::from),
            step,
            proptest::option::of(20_u16..=400),
            sound,
            any_strip(),
        )
            .prop_filter_map(
                "a valid row",
                |(instrument, cell, step, own_bpm, sound, strip)| {
                    let mut row =
                        TrackRow::from_notation(*Instrument::ALL.get(instrument)?, &cell, step)?;
                    row.own_bpm = own_bpm;
                    row.sound = sound;
                    row.strip = strip;
                    Some(row)
                },
            )
    }

    proptest::proptest! {
        /// Saving and loading again gives back the same model, for any valid model.
        #[test]
        fn every_valid_model_round_trips(
            rows in proptest::collection::vec(any_row(), 0..=MAX_TRACKS),
            bpm in 20_u16..=400,
            master in any_strip(),
        ) {
            let model = Model { rows, bpm, master };
            let text = to_json(&model)?;
            proptest::prop_assert_eq!(from_json(&text)?, model);
        }

        #[test]
        fn arbitrary_text_never_panics(text in ".{0,300}") {
            if let Ok(model) = from_json(&text) {
                assert_valid(&model)?;
            }
        }

        #[test]
        fn mutated_valid_files_never_panic(
            edits in proptest::collection::vec(
                (proptest::prelude::any::<usize>(), 0_u8..3, proptest::prelude::any::<char>()),
                1..6,
            ),
        ) {
            let mut chars: Vec<char> = fail(valid_text())?.chars().collect();
            for (at, kind, character) in edits {
                let position = at % (chars.len() + 1);
                match kind {
                    0 => chars.insert(position, character),
                    1 if position < chars.len() => chars[position] = character,
                    _ if position < chars.len() => { chars.remove(position); }
                    _ => {}
                }
            }
            let text: String = chars.into_iter().collect();
            if let Ok(model) = from_json(&text) {
                assert_valid(&model)?;
            }
        }
    }
}
