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
//! A track's `"instrument"` is one of the kit, or one that somebody made,
//! written out in full (see `instrument/file.rs`). Tracks with identical made
//! instruments share edits unless they have different `"instrument_copy"` labels.
//! The label is local to this pattern. An absent label means the original.
//!
//! A track's `"sound"` is `{ "builtin": 1 }` (its place in the instrument's
//! list of sounds, counted from 0), `{ "file": "sounds/kick.wav" }` for a file
//! replacing the first sound, or `{ "file_at": { "variant": 1, "file": "bell.wav" } }`
//! to keep another sound's playing part. A file in the folder of the pattern file,
//! or below it, is written as a path from that folder (with `/` between the
//! parts), so a folder with its sounds can be moved or shared; any other file
//! is written as an absolute path. A path from the folder may not leave it
//! (`..`); see `sound_path.rs`. The files of the sounds of a made
//! instrument are written by the same rules. Files from before sounds existed
//! have no `"sound"` and get `{ "builtin": 0 }`, and files with absolute paths
//! from before this still load.
//!
//! The optional `"eq"` holds the master equalizer in whole decibels, each from
//! -12 to 12, and the optional `"volume"` the master volume from 0 to 100.
//! A track has the same two optional fields for its own channel strip. Files
//! without them load with a flat equalizer and full volume.
//!
//! The `"version"` is 1 for the original kit, 2 for newer instruments and
//! 3 for a fixed limb, per-sound strokes, notes, Body or a WAV replacing a later sound.
//! Version 4 adds independent copies of identical instruments. Version 5
//! adds optional "swing" on the pattern and on each track. An omitted track
//! setting follows the pattern. "straight" on a track overrides the pattern.
//!
//! A track may also have `"muted": true` and `"solo": true`. They are only
//! written when true, and a file without them loads with both off.

pub mod session;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{Cell, ExactRatio, Instrument, Limb, Step, Swing, SwingAmount, Tempo};
use thiserror::Error;

use crate::files::{ReadError, read_limited, real_path, write_exact};
use crate::instrument::TrackInstrument;
use crate::instrument::file::InstrumentDto;
use crate::model::{
    BPM_RANGE, EqChoice, MAX_CELL_LEN, Model, SoundChoice, StepChoice, StripChoice, TUPLET_RANGE,
    TrackRow,
};
use crate::sound_path::{self, SoundPathError};
use crate::volume::Volume;

/// Version 4 distinguishes independent copies of the same made instrument.
const COPY_VERSION: u32 = 4;
/// Version 5 adds pattern swing and independent track choices.
const SWING_VERSION: u32 = 5;
/// The newest version the reader understands.
const FORMAT_VERSION: u32 = SWING_VERSION;
/// Version 3 adds fixed limbs, strokes, per-sound notes, Body and WAV replacements by slot.
const STROKE_VERSION: u32 = 3;
/// Version 2 covers made instruments and any newer instrument or sound of
/// the kit. Its readers can say which instrument or sound they don't know.
const INSTRUMENT_VERSION: u32 = 2;
/// The version that every release can read.
const FIRST_VERSION: u32 = 1;

/// The biggest pattern file that is read, in bytes. A full pattern,
/// with 16 tracks of 16 made sounds each, is about 90 KB, so 1 MiB is far more than
/// any real file needs.
const MAX_PATTERN_BYTES: u64 = 1024 * 1024;

/// Reasons a pattern cannot be saved or loaded.
#[derive(Debug, Error)]
pub enum StorageError {
    /// The pattern on disk is no longer the one the window opened.
    #[error("the file was changed outside this window")]
    Changed,
    /// The comparison failed, so it is unsafe to replace the file.
    #[error("could not check the file: {0}")]
    Check(#[source] std::io::Error),
    /// The file says it uses a format version this app does not know.
    #[error("unsupported file version {0}")]
    UnsupportedVersion(u32),
    /// The file is well-formed JSON but describes an impossible pattern.
    #[error("invalid pattern: {0}")]
    Invalid(String),
    /// The text is not JSON of the expected shape.
    #[error("not a Syzygy pattern file: {0}")]
    Json(#[from] serde_json::Error),
    /// The file could not be read or written.
    #[error("could not access the file: {0}")]
    Io(#[from] std::io::Error),
    /// The file is not a regular file, or too big.
    #[error("could not read the file: {0}")]
    Unreadable(ReadError),
    /// The file is not UTF-8.
    #[error("the file is not text (UTF-8)")]
    NotText,
    /// A sound file has a path that cannot be written.
    #[error("{0}")]
    SoundPath(#[from] SoundPathError),
}

/// A rejected value on write describes the current pattern, not the file on disk.
fn encoded<T>(result: serde_json::Result<T>) -> Result<T, StorageError> {
    result.map_err(|error| StorageError::Invalid(error.to_string()))
}

/// The whole file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDto {
    version: u32,
    bpm: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    swing: Option<SwingDto>,
    /// Left out in files from before the equalizer existed.
    #[serde(default)]
    eq: EqDto,
    /// The master volume; left out in files from before volumes existed.
    #[serde(default = "full_volume")]
    volume: i64,
    tracks: Vec<TrackDto>,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SwingDto {
    Straight,
    Eighth(AmountDto),
    Sixteenth(AmountDto),
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum AmountDto {
    Percent(u8),
    Triplet,
}

impl From<Swing> for SwingDto {
    fn from(swing: Swing) -> Self {
        let amount = |value| match value {
            SwingAmount::Percent(p) => AmountDto::Percent(p.get()),
            SwingAmount::Exact(ExactRatio::Triplet) => AmountDto::Triplet,
        };
        match swing {
            Swing::Straight => Self::Straight,
            Swing::Eighth(value) => Self::Eighth(amount(value)),
            Swing::Sixteenth(value) => Self::Sixteenth(amount(value)),
        }
    }
}

impl SwingDto {
    fn checked(self, version: u32) -> Result<Swing, String> {
        if version < SWING_VERSION {
            return Err("swing needs pattern version 5 or later".into());
        }
        let amount = |value| match value {
            AmountDto::Triplet => Ok(SwingAmount::TRIPLET),
            AmountDto::Percent(n) => SwingAmount::new(n).ok_or_else(|| {
                format!(
                    "swing {n}% is outside {} to {}%",
                    SwingAmount::RANGE.start(),
                    SwingAmount::RANGE.end()
                )
            }),
        };
        Ok(match self {
            Self::Straight => Swing::Straight,
            Self::Eighth(value) => Swing::Eighth(amount(value)?),
            Self::Sixteenth(value) => Swing::Sixteenth(amount(value)?),
        })
    }
}

/// The volume of a file that has none: full.
fn full_volume() -> i64 {
    i64::from(Volume::FULL.percent())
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
        let EqChoice { low, mid, high } = eq;
        Self {
            low: i64::from(low),
            mid: i64::from(mid),
            high: i64::from(high),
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
        .and_then(Volume::new)
        .ok_or_else(|| {
            format!(
                "{owner} volume {volume} is not between {} and {}",
                Volume::RANGE.start(),
                Volume::RANGE.end()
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    instrument_copy: Option<usize>,
    cell: String,
    step: StepDto,
    /// Left out or `null` when the track follows the master tempo.
    #[serde(default)]
    own_bpm: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    swing: Option<SwingDto>,
    /// Left out in files from before sounds existed.
    #[serde(default)]
    sound: SoundDto,
    /// A fixed limb, omitted for automatic sticking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    limb: Option<String>,
    /// Left out in files from before track volumes existed.
    #[serde(default = "full_volume")]
    volume: i64,
    /// Left out in files from before track equalizers existed.
    #[serde(default)]
    eq: EqDto,
    /// Left out when the track is not muted, as in files from before muting existed.
    #[serde(default, skip_serializing_if = "is_false")]
    muted: bool,
    /// Left out when the track is not soloed, as in files from before soloing existed.
    #[serde(default, skip_serializing_if = "is_false")]
    solo: bool,
}

/// Whether `value` is false, so that a default flag is not written.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the signature serde calls it with"
)]
const fn is_false(value: &bool) -> bool {
    !*value
}

/// The track's chosen sound, including the place a file takes.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SoundDto {
    Builtin(usize),
    File(String),
    FileAt { variant: usize, file: String },
}

impl Default for SoundDto {
    fn default() -> Self {
        Self::Builtin(0)
    }
}

impl SoundDto {
    /// The file's way of saying `sound`, for a pattern file in `dir`.
    fn new(sound: &SoundChoice, dir: &Path) -> Result<Self, StorageError> {
        let SoundChoice { variant, file } = sound;
        let Some(path) = file else {
            return Ok(Self::Builtin(*variant));
        };
        let file = sound_path::to_text(path, Some(dir))?;
        Ok(if *variant == 0 {
            Self::File(file)
        } else {
            Self::FileAt {
                variant: *variant,
                file,
            }
        })
    }
}

/// Checks an instrument's sound from the file, for a pattern file in `dir`, and turns it into the model's choice.
///
/// A path that is not absolute is from `dir` and may not leave it.
fn sound_choice(
    sound: &SoundDto,
    saved: &InstrumentDto,
    dir: &Path,
) -> Result<SoundChoice, String> {
    let (variant, file) = match sound {
        SoundDto::Builtin(variant) => (*variant, None),
        SoundDto::File(path) => (0, Some(path)),
        SoundDto::FileAt { variant, file } => (*variant, Some(file)),
    };
    let instrument = saved.instrument();
    let variant = match saved {
        InstrumentDto::Current(_) => variant,
        InstrumentDto::RideBell => match variant {
            0..=2 => variant + 3,
            _ => return Err(format!("unknown Ride bell sound {variant}")),
        },
    };
    let last = instrument.sounds().last();
    if variant > last {
        return Err(format!(
            "this version of Syzygy knows no sound {variant} of {}, only 0 to {last}",
            instrument.name()
        ));
    }
    let file = file
        .map(|path| sound_path::from_written(Path::new(path), Some(dir)))
        .transpose()
        .map_err(|error| error.to_string())?;
    Ok(SoundChoice { variant, file })
}

/// `instrument` with the paths of its sound files put through `map`. One of the
/// kit has none.
fn with_files(
    instrument: &TrackInstrument,
    map: impl Fn(&Path) -> Result<PathBuf, SoundPathError>,
) -> Result<TrackInstrument, SoundPathError> {
    Ok(match instrument.made() {
        Some(made) => Arc::new(made.map_files(map)?).into(),
        None => instrument.clone(),
    })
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

/// Checks a tempo from the file; `what` names it for the message.
fn tempo(bpm: u16, what: &str) -> Result<Tempo, String> {
    Tempo::new(bpm).map_err(|_| {
        format!(
            "{what} {bpm} is not between {} and {} BPM",
            BPM_RANGE.start(),
            BPM_RANGE.end()
        )
    })
}

fn check_cell(cell: &Cell) -> Result<(), String> {
    if cell.len().get() > MAX_CELL_LEN {
        return Err(format!("the cell has more than {MAX_CELL_LEN} steps"));
    }
    Ok(())
}

fn track_error(index: usize, problem: &str) -> StorageError {
    StorageError::Invalid(format!("track {}: {problem}", index + 1))
}

/// Checks one track from the file and builds the model row for it.
fn row_from_dto(dto: &TrackDto, dir: &Path, version: u32) -> Result<TrackRow, String> {
    // Every field by its name, so that one that is written cannot be forgotten here.
    let TrackDto {
        instrument,
        instrument_copy,
        cell,
        step,
        own_bpm,
        swing,
        sound,
        limb,
        volume,
        eq,
        muted,
        solo,
    } = dto;
    if instrument_copy.is_some()
        && (version < COPY_VERSION || instrument.instrument().made().is_none())
    {
        return Err(
            "only a made instrument in pattern version 4 or later can have a copy label".into(),
        );
    }
    let cell: Cell = cell.parse().map_err(|error| format!("{error}"))?;
    check_cell(&cell)?;
    let own_bpm = own_bpm.map(|bpm| tempo(bpm, "own tempo")).transpose()?;
    let step = step_choice(*step)?;
    let current = with_files(instrument.instrument(), |written| {
        sound_path::from_written(written, Some(dir))
    })
    .map_err(|error| error.to_string())?;
    let mut row = TrackRow::from_cell(current, cell, step);
    row.own_bpm = own_bpm;
    row.swing = swing.map(|value| value.checked(version)).transpose()?;
    row.sound = sound_choice(sound, instrument, dir)?;
    if let Some(code) = limb {
        let limb = Limb::ALL
            .into_iter()
            .find(|limb| limb.code() == code)
            .ok_or_else(|| format!("unknown limb \"{code}\""))?;
        if !row.can_use(limb) {
            return Err(format!("{} cannot play the selected stroke", limb.name()));
        }
        row.limb = Some(limb);
    }
    row.strip = strip_choice("track", *volume, *eq)?;
    row.muted = *muted;
    row.solo = *solo;
    Ok(row)
}

/// The version to write `model` as: the oldest one whose readers know all that
/// is in it.
///
/// A reader that meets a version it does not know says so, and keeps a recovery
/// copy. One that meets an instrument it does not know calls the file broken, and
/// Syzygy 0.5.5 and older then delete a recovery copy.
fn version_for(model: &Model, tracks: &[TrackDto]) -> u32 {
    // Here and below, each setting, unit, stroke and kind of sound by its name, so
    // that a new one cannot be added without a decision here. What no release knows
    // yet is not `FORMAT_VERSION` as it was released, but one more.
    let Model {
        rows,
        bpm: _,
        swing,
        master:
            StripChoice {
                volume: _,
                eq:
                    EqChoice {
                        low: _,
                        mid: _,
                        high: _,
                    },
            },
    } = model;
    // What version 1 knows, now and for ever: anything newer is not in here.
    let known = |row: &TrackRow| {
        let TrackRow {
            id: _,
            instrument,
            cell,
            step,
            notation: _,
            notation_error: _,
            own_bpm: _,
            swing: _,
            sound,
            limb: _,
            strip:
                StripChoice {
                    volume: _,
                    eq:
                        EqChoice {
                            low: _,
                            mid: _,
                            high: _,
                        },
                },
            muted: _,
            solo: _,
        } = row;
        let strokes = cell.steps().iter().all(|stroke| match stroke {
            Step::Rest | Step::Ghost | Step::Stroke | Step::Accent => true,
        });
        let step = match step {
            StepChoice::Quarter
            | StepChoice::Eighth
            | StepChoice::EighthTriplet
            | StepChoice::Sixteenth
            | StepChoice::Tuplet {
                strokes: _,
                beats: _,
            } => true,
        };
        let instruments = [
            Instrument::Kick,
            Instrument::Snare,
            Instrument::HiHat,
            Instrument::Ride,
        ];
        let sound = sound.variant < 3;
        strokes && step && sound && instruments.iter().any(|one| *instrument == *one)
    };
    // Built-in sounds are saved by index. Only made instruments carry knobs.
    if *swing != Swing::Straight || rows.iter().any(|row| row.swing.is_some()) {
        SWING_VERSION
    } else if tracks.iter().any(|track| track.instrument_copy.is_some()) {
        COPY_VERSION
    } else if rows.iter().any(|row| {
        row.limb.is_some()
            || (row.sound.file.is_some() && row.sound.variant != 0)
            || row
                .instrument
                .made()
                .is_some_and(|made| made.needs_new_format())
    }) {
        STROKE_VERSION
    } else if rows.iter().all(known) {
        FIRST_VERSION
    } else {
        INSTRUMENT_VERSION
    }
}

/// Refuses a file of a version that this app does not know.
fn check_version(version: u32) -> Result<(), StorageError> {
    if (FIRST_VERSION..=FORMAT_VERSION).contains(&version) {
        Ok(())
    } else {
        Err(StorageError::UnsupportedVersion(version))
    }
}

/// Writes `model` as pretty-printed JSON that ends with a newline, for a
/// pattern file in the folder `dir` (sounds inside it are written relative to it).
///
/// # Errors
///
/// Returns [`StorageError::SoundPath`] for a sound file whose path is not
/// valid UTF-8, or [`StorageError::Invalid`] for a pattern the reader would
/// reject, such as an instrument with duplicate sound names.
fn to_json(model: &Model, dir: &Path) -> Result<String, StorageError> {
    let mut text = encoded(serde_json::to_string_pretty(&pattern_file(model, dir)?))?;
    text.push('\n');
    Ok(text)
}

/// Both a saved file and a local session keep the last playable cell of each track.
fn pattern_file(model: &Model, dir: &Path) -> Result<FileDto, StorageError> {
    // Every field by its name, here and below, so that a new one is written or
    // left out on purpose.
    let Model {
        rows,
        bpm,
        swing,
        master: StripChoice { volume, eq },
    } = model;
    let mut tracks = Vec::<TrackDto>::with_capacity(rows.len());
    for (row, link) in rows.iter().zip(model.instrument_links()) {
        let TrackRow {
            id: _,
            instrument,
            // The cell is written, not the text field, which may hold unfinished typing.
            cell,
            step,
            notation: _,
            notation_error: _,
            own_bpm,
            swing,
            sound,
            limb,
            strip: StripChoice { volume, eq },
            muted,
            solo,
        } = row;
        let mut instrument = with_files(instrument, |path| {
            sound_path::to_text(path, Some(dir)).map(PathBuf::from)
        })?;
        // Compare the values as written. Two WAV paths or knob settings
        // that differ in memory can become identical in the file.
        if let TrackInstrument::Made(made) = &mut instrument {
            Arc::make_mut(made).sounds.settle();
        }
        let instrument_copy = if let Some(first) = link {
            tracks.get(first).and_then(|track| track.instrument_copy)
        } else {
            (instrument.made().is_some()
                && tracks
                    .iter()
                    .any(|track| track.instrument.instrument() == &instrument))
            .then_some(tracks.len())
        };
        tracks.push(TrackDto {
            instrument: InstrumentDto::Current(instrument),
            instrument_copy,
            cell: cell.to_string(),
            step: (*step).into(),
            own_bpm: own_bpm.map(Tempo::bpm),
            swing: swing.map(SwingDto::from),
            sound: SoundDto::new(sound, dir)?,
            limb: limb.map(|limb| limb.code().to_owned()),
            volume: i64::from(volume.percent()),
            eq: (*eq).into(),
            muted: *muted,
            solo: *solo,
        });
    }
    let file = FileDto {
        version: version_for(model, &tracks),
        bpm: bpm.bpm(),
        swing: (*swing != Swing::Straight).then(|| SwingDto::from(*swing)),
        eq: (*eq).into(),
        volume: i64::from(volume.percent()),
        tracks,
    };
    // Use the reader's limits before serialising, so a refusal names the
    // track and setting without a line and column in a file never written.
    checked_pattern(&file, dir)?;
    Ok(file)
}

/// Reads a model from JSON text and checks it completely. `dir` is the folder
/// of the pattern file, which a sound path that is not absolute starts from.
///
/// # Errors
///
/// Returns [`StorageError::Json`] for text that is not a pattern file,
/// [`StorageError::UnsupportedVersion`] for an unknown version, and
/// [`StorageError::Invalid`] (naming the track, counted from 1) for a tempo,
/// equalizer band outside -12 to 12 dB, volume outside 0 to 100, track count, cell, tuplet or built-in sound number that is out of range.
fn from_json(text: &str, dir: &Path) -> Result<Model, StorageError> {
    /// Just the version, so a newer file is reported as such instead of as unknown fields.
    #[derive(Deserialize)]
    struct Probe {
        version: u32,
    }
    let probe: Probe = serde_json::from_str(text)?;
    check_version(probe.version)?;
    checked_pattern(&serde_json::from_str(text)?, dir)
}

/// Applies the same limits to the pattern being opened or written.
fn checked_pattern(file: &FileDto, dir: &Path) -> Result<Model, StorageError> {
    let bpm = tempo(file.bpm, "tempo").map_err(StorageError::Invalid)?;
    let master = strip_choice("master", file.volume, file.eq).map_err(StorageError::Invalid)?;
    if file.tracks.len() > MAX_TRACKS {
        return Err(StorageError::Invalid(format!(
            "there are more than {MAX_TRACKS} tracks"
        )));
    }
    let mut rows = Vec::<TrackRow>::with_capacity(file.tracks.len());
    for (index, dto) in file.tracks.iter().enumerate() {
        let mut row =
            row_from_dto(dto, dir, file.version).map_err(|problem| track_error(index, &problem))?;
        // After a move, different paths in the file may resolve to the same WAV.
        if row.instrument.made().is_some()
            && let Some((earlier, _)) = rows.iter().zip(&file.tracks).find(|(_, saved)| {
                saved.instrument_copy == dto.instrument_copy && saved.instrument == dto.instrument
            })
        {
            row.instrument = earlier.instrument.clone();
        }
        rows.push(row);
    }
    let swing = file
        .swing
        .map(|value| value.checked(file.version))
        .transpose()
        .map_err(StorageError::Invalid)?
        .unwrap_or(Swing::Straight);
    Ok(Model {
        rows,
        bpm,
        swing,
        master,
    })
}

/// Relative sound names are resolved exactly once, even when the caller
/// asks for a pattern such as `./band/groove.json`.
fn sound_folder(path: &Path) -> std::io::Result<PathBuf> {
    let mut folder = std::path::absolute(path)?;
    folder.pop();
    Ok(folder)
}

/// In a small data folder one listing usually rules out every reverse
/// link. Stop at a large listing or the first uncertainty and check the
/// known names instead.
fn no_links(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.enumerate().all(|(index, entry)| {
            index < 128
                && entry
                    .and_then(|e| e.file_type())
                    .is_ok_and(|kind| !kind.is_symlink())
        })
    })
}

/// Patterns and exports must never replace a file managed by the app.
/// Check both the chosen name and the target of an alias.
#[must_use]
pub fn reserved(path: &Path, folder: Option<&Path>) -> bool {
    use crate::{files, instrument::shelf, recovery, settings};

    let Some(folder) = folder else {
        return false;
    };
    let target = files::destination(path);
    let canonical = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
    if path.parent() != Some(folder) && target.parent() != Some(&canonical) && no_links(folder) {
        return false;
    }
    let library = canonical.join(shelf::FILE_NAME);
    let managed = [
        canonical.join(session::FILE_NAME),
        canonical.join(settings::FILE_NAME),
        files::lock_path(&library),
        library,
    ];
    // A folder may allow opening its files by name but refuse listing.
    // The work stays bounded even when the user keeps many patterns here.
    managed
        .into_iter()
        .chain(recovery::reserved_paths(&canonical))
        .any(|own| {
            if files::same_destination(&own, path) || files::same_destination(&own, &target) {
                return true;
            }
            if !own.is_symlink() {
                return false;
            }
            let real = files::destination(&own);
            files::same_destination(&real, &target)
                || (own.ends_with(shelf::FILE_NAME)
                    && files::same_destination(&files::lock_path(&real), &target))
        })
}

/// Saves `model` to the file at `path`, replacing it if it exists.
///
/// The text is written to a temporary file next to `path` and moved over it,
/// so a failure half way never leaves a broken or half-written pattern behind.
/// When `path` is a symbolic link, the file it points to is written, and sound
/// paths are written from that file's folder.
///
/// # Errors
///
/// Returns [`StorageError::Invalid`] for a pattern outside the reader's limits,
/// [`StorageError::Io`] if the file cannot be written, or an error that says
/// why the pattern cannot be written as text.
pub fn save(path: &Path, model: &Model) -> Result<(), StorageError> {
    save_document(path, model, None)
}

/// For Save, compare the file with the last known pattern before replacing it.
/// Pass `None` for Save as, where the user chose the destination explicitly.
/// A concurrent write between the check and the rename can still be lost.
///
/// # Errors
///
/// [`StorageError::Changed`] if another writer changed the file,
/// [`StorageError::Check`] if it cannot be checked, or a [`save`] error.
pub fn save_document(
    path: &Path,
    model: &Model,
    expected: Option<&Model>,
) -> Result<(), StorageError> {
    let real = real_path(path)?;
    let text = save_text(&real, model)?;
    if let Some(expected) = expected
        && holds_something_else(&real, expected).map_err(StorageError::Check)?
    {
        return Err(StorageError::Changed);
    }
    Ok(write_exact(&real, text.as_bytes())?)
}

/// Quit checks the same encoding and size limits before offering recovery.
pub(crate) fn save_text(path: &Path, model: &Model) -> Result<String, StorageError> {
    let text = to_json(model, &sound_folder(path)?)?;
    check_size(text.len())?;
    Ok(text)
}

/// Both pattern and session readers bound their input. Never replace a
/// readable copy with one too big for the next launch.
fn check_size(bytes: usize) -> Result<(), StorageError> {
    if bytes as u64 > MAX_PATTERN_BYTES {
        return Err(StorageError::Invalid(format!(
            "the file would be larger than {MAX_PATTERN_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Loads a model from the file at `path`. When `path` is a symbolic link,
/// relative sound paths start at the folder of the file it points to.
///
/// # Errors
///
/// Returns [`StorageError::Io`] if the file cannot be opened,
/// [`StorageError::Unreadable`] if it is not a regular file or is bigger than
/// `MAX_PATTERN_BYTES`, [`StorageError::NotText`] if it is not UTF-8, or any
/// error that says what in the text is not a pattern.
pub fn load(path: &Path) -> Result<Model, StorageError> {
    load_with_folder(path).map(|(model, _)| model)
}

/// Keep the folder used to resolve sound names for any subsequent comparison.
fn load_with_folder(path: &Path) -> Result<(Model, PathBuf), StorageError> {
    // Not `read_to_string`: a pattern is a few kilobytes, so anything bigger,
    // endless (`/dev/zero`) or blocking (a pipe) is refused before it is read.
    let bytes = read_limited(path, MAX_PATTERN_BYTES).map_err(|error| match error {
        ReadError::Io(error) => StorageError::Io(error),
        other => StorageError::Unreadable(other),
    })?;
    let text = String::from_utf8(bytes).map_err(|_| StorageError::NotText)?;
    // Some editors put a byte order mark before the text.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
    let dir = sound_folder(&real_path(path)?)?;
    Ok((from_json(text, &dir)?, dir))
}

/// Compare as written, since a WAV can have more than one path. A missing
/// file is safe to save over but cannot be offered for recovery.
pub(crate) fn file_matches(path: &Path, expected: &Model) -> Result<bool, StorageError> {
    let (found, dir) = load_with_folder(path)?;
    Ok(matches!((to_json(&found, &dir), to_json(expected, &dir)),
            (Ok(a), Ok(b)) if a == b))
}

/// Whether the file at `path`, which had the pattern `expected`, has something
/// else by now. A file that is gone has nothing that could be lost.
///
/// # Errors
///
/// The error of the system if it is there but cannot be looked at.
pub fn holds_something_else(path: &Path, expected: &Model) -> std::io::Result<bool> {
    match file_matches(path, expected) {
        Ok(same) => Ok(!same),
        Err(StorageError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(StorageError::Io(error)) => Err(error),
        Err(_) => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::four_tracks;
    use crate::instrument::kit::Kit;
    use crate::instrument::{MadeInstrument, MadeSound, Name, SoundList, Tint};
    use std::error::Error;
    use std::io::ErrorKind;
    use syzygy_engine::Instrument;
    use syzygy_engine::PercussionKey;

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
        let error = from_json(text, Path::new("")).err().ok_or("it loaded")?;
        assert!(matches!(error, StorageError::Invalid(_)), "{error:?}");
        Ok(error.to_string().replacen("invalid pattern: ", "", 1))
    }

    fn tuplet_model() -> Result<Model, StorageError> {
        let kick = TrackRow::from_notation(Instrument::Kick, "X...", StepChoice::Sixteenth)
            .ok_or(StorageError::Invalid("bad notation".to_owned()))?;
        let mut bell = TrackRow::from_notation(
            Instrument::Ride,
            "X.xx.",
            StepChoice::Tuplet {
                strokes: 5,
                beats: 4,
            },
        )
        .ok_or(StorageError::Invalid("bad notation".to_owned()))?;
        bell.own_bpm = Some(Tempo::clamped(133));
        bell.sound = SoundChoice::file(PathBuf::from("/sounds/bell.wav"));
        bell.strip = StripChoice::new(25, EqChoice::new(2, -5, 12));
        Ok(Model {
            rows: vec![kick, bell],
            bpm: Tempo::clamped(90),
            swing: Swing::Straight,
            master: StripChoice::new(70, EqChoice::new(-3, 0, 6)),
        })
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_session_link_protects_its_future_target() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let data = dir.path().join("data");
        std::fs::create_dir(&data)?;
        let link = data.join(session::FILE_NAME);
        std::os::unix::fs::symlink("../draft.json", &link)?;
        let target = dir.path().join("draft.json");
        assert!(reserved(&target, Some(&data)));
        assert!(!reserved(&data.join("draft.json"), Some(&data)));
        assert!(!target.exists());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_searchable_data_folder_protects_links_even_when_it_cannot_be_listed()
    -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let data = dir.path().join("data");
        std::fs::create_dir(&data)?;
        let song = dir.path().join("song.json");
        let kept = dir.path().join("kept.json");
        symlink("../song.json", data.join(crate::recovery::FILE_NAME))?;
        symlink("../kept.json", data.join("recovery-kept-99.json"))?;
        let permissions = std::fs::metadata(&data)?.permissions();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o300))?;
        let results =
            [&song, &kept, &dir.path().join("other.json")].map(|path| reserved(path, Some(&data)));
        std::fs::set_permissions(&data, permissions)?;
        assert_eq!(results, [true, true, false]);
        Ok(())
    }

    #[test]
    fn a_new_data_folder_reserves_its_files_before_the_first_write() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let data = dir.path().join("data");
        let pattern = dir.path().join(session::FILE_NAME);
        let session = data.join(session::FILE_NAME);
        assert!(reserved(&session, Some(&data)));
        assert!(!reserved(&session, None));
        assert!(!reserved(&pattern, Some(&data)));
        let model = four_tracks();
        save(&pattern, &model)?;
        assert_eq!(load(&pattern)?, model);
        assert!(!data.exists());
        Ok(())
    }

    #[test]
    fn equal_instruments_keep_separate_edit_groups_in_files_and_sessions()
    -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("groove.json");
        let session = dir.path().join("last.json");
        let mut model = four_tracks();
        let first = Arc::new(crate::fixtures::shaker()?);
        let second = Arc::new(first.independent_copy());
        for (row, made) in model
            .rows
            .iter_mut()
            .zip([&first, &second, &first, &second])
        {
            row.set_instrument(Arc::clone(made));
        }
        let backup = dir.path().join("recovery.json");
        // Swing must win over the copy labels when choosing the file version.
        for (swing, choice, version) in [
            (Swing::Straight, None, 4),
            (
                Swing::Sixteenth(SwingAmount::TRIPLET),
                Some(Swing::Straight),
                5,
            ),
            (
                Swing::Straight,
                Some(Swing::Eighth(SwingAmount::DEFAULT)),
                5,
            ),
            (Swing::Straight, None, 4),
        ] {
            model.swing = swing;
            crate::fixtures::row_mut(&mut model, 1)?.swing = choice;
            save(&file, &model)?;
            let text: serde_json::Value = serde_json::from_slice(&std::fs::read(&file)?)?;
            assert_eq!(text.get("version"), Some(&serde_json::json!(version)));
            assert!(!holds_something_else(&file, &model)?);
            crate::recovery::write(&backup, &model)?;
            let recovered = crate::recovery::prepare(Some(backup.clone()))
                .offer
                .ok_or("missing recovery pattern")?;
            let mut draft = model.clone();
            draft.set_notation(1, "Xx?");
            session::write(&session, &draft, None)?;
            let resumed = session::read(&session)?.ok_or("no session")?.model;
            assert_eq!(resumed, draft);
            for mut opened in [load(&file)?, resumed, recovered] {
                assert_eq!(opened.swing, swing);
                assert_eq!(opened.rows.get(1).ok_or("second row")?.swing, choice);
                opened.add_sound(3);
                let counts: Vec<_> = opened
                    .rows
                    .iter()
                    .map(|row| row.instrument.sounds().count())
                    .collect();
                assert_eq!(counts, [1, 2, 1, 2]);
                opened.add_sound(0);
                assert_eq!(opened.made_instruments().len(), 2);
                for row in &opened.rows {
                    assert_eq!(row.instrument.sounds().count(), 2);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn moving_a_pattern_can_make_two_wav_paths_match_without_linking_edits()
    -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        std::fs::create_dir(&old)?;
        std::fs::create_dir(&new)?;
        let shaker = |folder: &Path| -> Result<_, Box<dyn Error>> {
            let mut made = crate::fixtures::shaker()?;
            made.sounds.get_mut(0).file = Some(folder.join("kick.wav"));
            Ok(Arc::new(made))
        };
        let first = shaker(&old)?;
        let second = shaker(&new)?;
        let mut model = four_tracks();
        for (row, made) in model.rows.iter_mut().zip([&first, &second, &first]) {
            row.set_instrument(Arc::clone(made));
        }

        // Only the first instrument's WAV is relative to the pattern.
        let path = new.join("groove.json");
        save(&old.join("groove.json"), &model)?;
        std::fs::rename(old.join("groove.json"), &path)?;
        let moved = load(&path)?;
        assert_eq!(moved.made_of(0), moved.made_of(1));
        assert!(!holds_something_else(&path, &moved)?);

        // Both WAVs are now relative. Only tracks 1 and 3 share edits.
        save(&path, &moved)?;
        let session_path = new.join("last-session.json");
        session::write(&session_path, &moved, None)?;
        let resumed = session::read(&session_path)?.ok_or("no session")?.model;
        for mut opened in [moved, load(&path)?, resumed] {
            opened.add_sound(0);
            let counts: Vec<_> = opened
                .rows
                .iter()
                .take(3)
                .map(|row| row.instrument.sounds().count())
                .collect();
            assert_eq!(counts, [2, 1, 2]);
        }
        Ok(())
    }

    #[test]
    fn separate_instruments_can_reach_the_same_knob_limit_on_disk() -> Result<(), Box<dyn Error>> {
        let mut model = four_tracks();
        for (row, value) in model.rows.iter_mut().zip([1.0, 1.1]) {
            let mut made = crate::fixtures::shaker()?;
            let design = &mut made.sounds.get_mut(0).design;
            *crate::fixtures::knob(design, "brightness")? = value;
            row.set_instrument(Arc::new(made));
        }
        let dir = Path::new("");
        let text = to_json(&model, dir)?;
        let mut opened = from_json(&text, dir)?;
        assert_eq!(opened.made_of(0), opened.made_of(1));
        opened.add_sound(0);
        let other = opened.made_of(1).ok_or("no second instrument")?;
        assert_eq!(other.sounds.count(), 1);
        Ok(())
    }

    #[test]
    fn shared_instruments_keep_the_old_format_and_bad_copy_labels_are_refused()
    -> Result<(), Box<dyn Error>> {
        let mut model = four_tracks();
        let first = Arc::new(crate::fixtures::shaker()?);
        for row in model.rows.iter_mut().take(2) {
            row.set_instrument(Arc::clone(&first));
        }
        let text = to_json(&model, Path::new(""))?;
        assert!(text.contains("\"version\": 2"));
        assert!(!text.contains("instrument_copy"));
        assert_eq!(from_json(&text, Path::new(""))?, model);

        let labelled = text.replacen("\"cell\":", "\"instrument_copy\": 1, \"cell\":", 1);
        let kit = r#"{"version":4,"bpm":100,"tracks":[
            {"instrument":"kick","instrument_copy":1,"cell":"X","step":"eighth"}
        ]}"#;
        for invalid in [labelled.as_str(), kit] {
            assert_eq!(
                invalid_message(invalid)?,
                "track 1: only a made instrument in pattern version 4 or later can have a copy label"
            );
        }
        Ok(())
    }

    #[test]
    fn the_default_model_round_trips() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        assert_eq!(
            from_json(&to_json(&model, Path::new(""))?, Path::new(""))?,
            model
        );
        Ok(())
    }

    #[test]
    fn a_reordered_model_is_saved_in_the_new_order_and_opens_in_it() -> Result<(), Box<dyn Error>> {
        let original = four_tracks();
        let mut model = original.clone();
        model.move_row(0, 2);
        let text = to_json(&model, Path::new(""))?;
        // The tracks of the file are in the order of the rows.
        let places: Vec<_> = ["hi_hat", "snare", "ride", "kick"]
            .iter()
            .map(|name| text.find(&format!("\"instrument\": \"{name}\"")))
            .collect();
        assert!(places.iter().all(Option::is_some), "{places:?}");
        assert!(places.windows(2).all(|pair| pair.first() < pair.get(1)));
        let opened = from_json(&text, Path::new(""))?;
        assert_eq!(opened, model);
        assert_ne!(opened, original);
        let instruments: Vec<_> = opened
            .rows
            .iter()
            .map(|row| row.instrument.clone())
            .collect();
        assert_eq!(
            instruments,
            [
                Instrument::HiHat,
                Instrument::Snare,
                Instrument::Ride,
                Instrument::Kick
            ]
        );
        Ok(())
    }

    #[test]
    fn a_tuplet_row_with_its_own_tempo_round_trips() -> Result<(), Box<dyn Error>> {
        let model = tuplet_model()?;
        assert_eq!(
            from_json(&to_json(&model, Path::new(""))?, Path::new(""))?,
            model
        );
        Ok(())
    }

    /// A new setting must not show up in here: it is written only where it is used.
    /// Every release has to go on reading version 1, and none reads a field that it
    /// does not know.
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
        let today = expected.replace("ride_bell", "ride");
        assert_eq!(to_json(&tuplet_model()?, Path::new(""))?, today);
        let mut old = tuplet_model()?;
        old.rows.last_mut().ok_or("no bell")?.sound.variant = 3;
        let old_model = from_json(expected, Path::new(""))?;
        assert_eq!(old_model, old);
        assert_eq!(
            from_json(&to_json(&old, Path::new(""))?, Path::new(""))?,
            old
        );
        Ok(())
    }

    #[test]
    fn mute_and_solo_round_trip_and_are_only_written_when_on() -> Result<(), Box<dyn Error>> {
        let mut model = tuplet_model()?;
        model.rows.first_mut().ok_or("no kick")?.muted = true;
        model.rows.get_mut(1).ok_or("no bell")?.solo = true;
        let text = to_json(&model, Path::new(""))?;
        assert_eq!(from_json(&text, Path::new(""))?, model);
        assert_eq!(text.matches("\"muted\": true").count(), 1);
        assert_eq!(text.matches("\"solo\": true").count(), 1);
        assert!(!text.contains("false"));
        // A pattern that mutes nothing is written exactly as before there was a mute.
        let plain = to_json(&tuplet_model()?, Path::new(""))?;
        assert!(!plain.contains("muted") && !plain.contains("solo"));
        Ok(())
    }

    #[test]
    fn a_file_from_before_mute_and_solo_loads_with_both_off() -> Result<(), Box<dyn Error>> {
        let text = file_with(120, &track("X...", "\"quarter\"", "null"));
        let model = from_json(&text, Path::new(""))?;
        assert!(model.rows.iter().all(|row| !row.muted && !row.solo));
        // Written out, it is the same file again but for the defaults.
        let explicit = file_with(
            120,
            r#"{ "instrument": "kick", "cell": "X...", "step": "quarter", "muted": false, "solo": false }"#,
        );
        assert_eq!(from_json(&explicit, Path::new(""))?, model);
        let on = file_with(
            120,
            r#"{ "instrument": "kick", "cell": "X...", "step": "quarter", "muted": true }"#,
        );
        let loaded = from_json(&on, Path::new(""))?;
        assert!(loaded.rows.first().ok_or("no row")?.muted);
        assert!(!loaded.rows.first().ok_or("no row")?.solo);
        Ok(())
    }

    #[test]
    fn mute_must_be_true_or_false() {
        let text = file_with(
            120,
            r#"{ "instrument": "kick", "cell": "X...", "step": "quarter", "muted": 1 }"#,
        );
        assert!(matches!(
            from_json(&text, Path::new("")),
            Err(StorageError::Json(_))
        ));
    }

    #[test]
    fn every_fixed_subdivision_round_trips() -> Result<(), Box<dyn Error>> {
        let mut model = four_tracks();
        let dir = Path::new("");
        for step in StepChoice::PRESETS {
            crate::fixtures::row_mut(&mut model, 0)?.step = step;
            assert_eq!(from_json(&to_json(&model, dir)?, dir)?, model);
        }
        Ok(())
    }

    #[test]
    fn every_instrument_and_step_name_loads() -> Result<(), Box<dyn Error>> {
        let names = Instrument::ALL.map(Instrument::id);
        let steps = ["quarter", "eighth", "eighth_triplet", "sixteenth"];
        for (name, step) in names.iter().zip(steps.iter().cycle()) {
            let text = file_with(
                100,
                &format!(
                    r#"{{ "instrument": "{name}", "cell": "X", "step": "{step}", "own_bpm": null }}"#
                ),
            );
            from_json(&text, Path::new(""))?;
        }
        Ok(())
    }

    #[test]
    fn an_unknown_instrument_is_named_in_the_message() -> Result<(), Box<dyn Error>> {
        let text = file_with(
            100,
            r#"{ "instrument": "gong", "cell": "X", "step": "eighth" }"#,
        );
        let error = from_json(&text, Path::new(""))
            .err()
            .ok_or("opened")?
            .to_string();
        assert!(error.contains("unknown instrument \"gong\""), "{error}");
        assert!(error.contains("hi_hat"), "{error}");
        Ok(())
    }

    #[test]
    fn ride_bell_files_open_as_the_corresponding_sound_of_one_ride() -> Result<(), Box<dyn Error>> {
        let file = |variant: usize| {
            let sound = format!(r#"{{"builtin":{variant}}}"#);
            file_with(100, &with_sound(&sound).replace("kick", "ride_bell"))
        };
        for (index, expected) in ["Clear", "Low", "Ping"].into_iter().enumerate() {
            let model = from_json(&file(index), Path::new(""))?;
            let row = model.rows.first().ok_or("no row")?;
            assert_eq!(row.instrument, Instrument::Ride);
            assert_eq!(row.selected_sound().name.as_str(), expected);
            assert_eq!(row.to_track(model.bpm, model.swing).part.key().number(), 53);
            let text = to_json(&model, Path::new(""))?;
            assert!(!text.contains("ride_bell"));
            assert_eq!(from_json(&text, Path::new(""))?, model);
        }
        assert!(invalid_message(&file(3))?.contains("Ride bell sound 3"));
        assert!(invalid_message(&file(usize::MAX))?.contains("Ride bell sound"));
        Ok(())
    }

    #[test]
    fn the_sounds_of_saved_files_keep_their_places() {
        // A file refers to a built-in sound by its place in the list, so new
        // ones may only follow these.
        let released = [
            (Instrument::Kick, ["Deep", "Punchy", "Tight"]),
            (Instrument::Snare, ["Crack", "Fat", "Rim"]),
            (Instrument::HiHat, ["Closed", "Half-open", "Open"]),
            (Instrument::Ride, ["Bright", "Dark", "Wash"]),
            (Instrument::Cowbell, ["Medium", "Low", "High"]),
            (Instrument::Tom, ["Low", "Mid", "High"]),
        ];
        for (instrument, names) in released {
            let sounds = Kit::shipped().sounds(instrument).names();
            assert!(sounds.starts_with(&names), "{instrument}");
        }
    }

    #[test]
    fn a_missing_own_bpm_means_none() -> Result<(), Box<dyn Error>> {
        let text = file_with(
            100,
            r#"{ "instrument": "snare", "cell": "X.", "step": "eighth" }"#,
        );
        let model = from_json(&text, Path::new(""))?;
        assert_eq!(model.rows.first().ok_or("no row")?.own_bpm, None);
        Ok(())
    }

    #[test]
    fn a_file_without_sounds_gets_the_first_builtin() -> Result<(), Box<dyn Error>> {
        // The shape of a file saved before sounds existed.
        let text = file_with(100, &track("X", r#""eighth""#, "null"));
        assert!(!text.contains("sound"));
        let model = from_json(&text, Path::new(""))?;
        assert_eq!(
            model.rows.first().ok_or("no row")?.sound,
            SoundChoice::builtin(0)
        );
        Ok(())
    }

    #[test]
    fn builtin_and_file_sounds_round_trip() -> Result<(), Box<dyn Error>> {
        let mut model = tuplet_model()?;
        model.rows.first_mut().ok_or("no row")?.sound = SoundChoice::builtin(2);
        let text = to_json(&model, Path::new(""))?;
        assert!(text.contains(r#""builtin": 2"#), "{text}");
        assert_eq!(from_json(&text, Path::new(""))?, model);
        Ok(())
    }

    /// A track line with the given `"sound"` JSON.
    fn with_sound(sound: &str) -> String {
        format!(r#"{{ "instrument": "kick", "cell": "X", "step": "eighth", "sound": {sound} }}"#)
    }

    #[test]
    fn a_builtin_sound_number_out_of_range_names_the_track() -> Result<(), Box<dyn Error>> {
        // `with_sound` makes a kick.
        let last = Kit::shipped().sounds(Instrument::Kick).last();
        let file =
            |sound: usize| file_with(100, &with_sound(&format!(r#"{{ "builtin": {sound} }}"#)));
        from_json(&file(last), Path::new(""))?;
        let message = invalid_message(&file(last + 1))?;
        assert!(message.starts_with("track 1:"), "{message}");
        let expected = format!("knows no sound {} of Kick, only 0 to {last}", last + 1);
        assert!(message.contains(&expected), "{message}");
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
                    from_json(&file_with(100, &with_sound(sound)), Path::new("")),
                    Err(StorageError::Json(_))
                ),
                "{sound}"
            );
        }
    }

    #[test]
    fn a_loaded_row_is_consistent() -> Result<(), Box<dyn Error>> {
        let model = from_json(
            &file_with(100, &track("X.x", r#""eighth""#, "null")),
            Path::new(""),
        )?;
        let row = model.rows.first().ok_or("no row")?;
        assert_eq!(row.cell, "X.x".parse::<Cell>()?);
        assert_eq!(row.step, StepChoice::Eighth);
        assert_eq!(row.notation, "X.x");
        assert_eq!(row.notation_error, None);
        Ok(())
    }

    #[test]
    fn an_unknown_version_is_refused() {
        for version in [0, 6] {
            let text = format!(r#"{{ "version": {version}, "something": "new" }}"#);
            assert!(matches!(
                from_json(&text, Path::new("")),
                Err(StorageError::UnsupportedVersion(found)) if found == version
            ));
        }
    }

    #[test]
    fn a_pattern_that_old_releases_do_not_know_says_so_in_its_version() -> Result<(), Box<dyn Error>>
    {
        let version = |model: &Model| -> Result<u64, Box<dyn Error>> {
            let text = to_json(model, Path::new(""))?;
            assert_eq!(&from_json(&text, Path::new(""))?, model);
            let file: serde_json::Value = serde_json::from_str(&text)?;
            Ok(file
                .get("version")
                .and_then(serde_json::Value::as_u64)
                .ok_or("no version")?)
        };
        // The instruments still saved under their 0.5.5 ids.
        let old = [
            Instrument::Kick,
            Instrument::Snare,
            Instrument::HiHat,
            Instrument::Ride,
        ];
        let mut model = four_tracks();
        model.rows.push(
            TrackRow::from_notation(Instrument::Kick, "X.xg", StepChoice::DEFAULT_TUPLET)
                .ok_or("no row")?,
        );
        for instrument in old {
            for sound in 0..3 {
                let row = model.rows.first_mut().ok_or("no row")?;
                row.set_instrument(instrument);
                row.sound = SoundChoice::builtin(sound);
                assert_eq!(version(&model)?, 1, "{instrument} {sound}");
            }
        }
        for new in [
            TrackInstrument::from(Instrument::Cowbell),
            TrackInstrument::from(Instrument::Tom),
            Arc::new(crate::fixtures::shaker()?).into(),
        ] {
            let mut model = four_tracks();
            model.rows.last_mut().ok_or("no row")?.set_instrument(new);
            assert_eq!(version(&model)?, 2);
        }
        // Old readers know only three sounds on each instrument of the kit.
        let row = model.rows.first_mut().ok_or("no row")?;
        row.set_instrument(Instrument::Ride);
        row.sound = SoundChoice::builtin(3);
        assert_eq!(version(&model)?, 2);
        Ok(())
    }

    #[test]
    fn a_fixed_limb_follows_the_track_in_files_and_sessions() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let session = dir.path().join("last.json");
        let mut model = four_tracks();
        let original = to_json(&model, dir.path())?;
        assert!(!original.contains("\"limb\""));
        for limb in Limb::ALL {
            let mut model = model.clone();
            let index = if limb.is_hand() { 1 } else { 3 };
            model.rows.get_mut(index).ok_or("missing row")?.limb = Some(limb);
            model.move_row(index, 0);
            let text = to_json(&model, dir.path())?;
            assert!(text.contains("\"version\": 3"));
            let json: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(
                json.pointer("/tracks/0/limb")
                    .and_then(serde_json::Value::as_str),
                Some(limb.code())
            );
            assert_eq!(from_json(&text, dir.path())?, model);
            model.set_notation(0, "X?");
            session::write(&session, &model, None)?;
            assert_eq!(session::read(&session)?.ok_or("no session")?.model, model);
        }
        model.rows.first_mut().ok_or("missing ride")?.limb = Some(Limb::LeftHand);
        let bad = to_json(&model, dir.path())?.replace("\"LH\"", "\"RH2\"");
        let problem = invalid_message(&bad)?;
        assert!(
            problem.contains("track 1") && problem.contains("unknown limb"),
            "{problem}"
        );
        Ok(())
    }

    #[test]
    fn an_impossible_limb_leaves_both_files_intact() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let session = dir.path().join("session.json");
        let file = dir.path().join("pattern.json");
        let mut model = four_tracks();
        save(&file, &model)?;
        session::write(&session, &model, None)?;
        let old_file = std::fs::read(&file)?;
        let old_session = std::fs::read(&session)?;
        model.rows.first_mut().ok_or("missing ride")?.limb = Some(Limb::LeftFoot);
        for result in [save(&file, &model), session::write(&session, &model, None)] {
            let error = result.err().ok_or("accepted a foot on a ride")?.to_string();
            assert!(
                error.contains("track 1") && error.contains("Left foot"),
                "{error}"
            );
        }
        assert_eq!(std::fs::read(&file)?, old_file);
        assert_eq!(std::fs::read(&session)?, old_session);
        Ok(())
    }

    #[test]
    fn a_track_file_keeps_its_choice_in_the_pattern_and_session() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let session = dir.path().join("last.json");
        let mut model = four_tracks();
        for (variant, expected) in [(0, 1), (1, 3)] {
            model.set_sound(
                0,
                SoundChoice {
                    variant,
                    file: Some(dir.path().join("my.wav")),
                },
            );
            let text = to_json(&model, dir.path())?;
            let file: serde_json::Value = serde_json::from_str(&text)?;
            let version = file.get("version").and_then(serde_json::Value::as_u64);
            assert_eq!(version, Some(expected));
            assert!(!text.contains(dir.path().to_string_lossy().as_ref()));
            assert_eq!(from_json(&text, dir.path())?, model);
            session::write(&session, &model, None)?;
            assert_eq!(session::read(&session)?.ok_or("no session")?.model, model);
        }
        for (sound, problem) in [
            (
                r#"{"file_at":{"variant":99,"file":"mine.wav"}}"#,
                "knows no sound 99",
            ),
            (
                r#"{"file_at":{"variant":1,"file":"../mine.wav"}}"#,
                "folder",
            ),
        ] {
            let message = invalid_message(&file_with(100, &with_sound(sound)))?;
            assert!(message.contains(problem), "{message}");
        }
        Ok(())
    }

    #[test]
    fn a_stroke_note_or_name_choice_survives_even_on_an_unselected_sound()
    -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let session = dir.path().join("last.json");
        let bell = syzygy_engine::Articulation::RideBell;
        for (stroke, key, follow) in [
            (Some(bell), 70, false),
            (None, 53, false),
            (Some(bell), 60, true),
            (None, 70, true),
        ] {
            let mut made = crate::fixtures::shaker()?;
            let second = made.sounds.add_like(0).ok_or("no second sound")?;
            let sound = made.sounds.get_mut(second);
            sound.articulation = stroke;
            sound.key = PercussionKey::new(key).ok_or("not a percussion note")?;
            sound.use_preset_name = follow;
            let mut model = four_tracks();
            model
                .rows
                .first_mut()
                .ok_or("no track")?
                .set_instrument(Arc::new(made));
            let text = to_json(&model, dir.path())?;
            assert!(text.contains("\"version\": 3"));
            let mut read = from_json(&text, dir.path())?;
            assert_eq!(read, model);
            session::write(&session, &model, None)?;
            assert_eq!(session::read(&session)?.ok_or("no session")?.model, model);
            read.set_sound(0, SoundChoice::builtin(second));
            let part = read
                .rows
                .first()
                .ok_or("no track")?
                .to_track(read.bpm, read.swing)
                .part;
            assert_eq!((part.articulation(), part.key().number()), (stroke, key));
        }
        Ok(())
    }

    #[test]
    fn a_made_sound_with_body_needs_pattern_version_three() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let session = dir.path().join("last.json");
        for start in Instrument::ALL {
            for (body, expected) in [(0.0, 2), (0.01, 3)] {
                let mut made = crate::fixtures::shaker()?;
                let mut design = Kit::shipped().start(start);
                let knob = design
                    .knobs()
                    .into_iter()
                    .find(|k| k.id == "body")
                    .ok_or("no Body")?;
                *knob.value = body;
                let next = made.sounds.add_like(0).ok_or("no second sound")?;
                made.sounds.get_mut(next).design = design;
                let mut model = four_tracks();
                // This track still plays the first sound. The file keeps both.
                model
                    .rows
                    .last_mut()
                    .ok_or("no track")?
                    .set_instrument(Arc::new(made));
                let text = to_json(&model, dir.path())?;
                let json: serde_json::Value = serde_json::from_str(&text)?;
                assert_eq!(
                    json.get("version").and_then(serde_json::Value::as_u64),
                    Some(expected)
                );
                assert_eq!(text.contains("\"body\""), body > 0.0);
                assert_eq!(from_json(&text, dir.path())?, model);
                session::write(&session, &model, None)?;
                assert_eq!(session::read(&session)?.ok_or("no session")?.model, model);
            }
        }
        Ok(())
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
        from_json(
            &file_with(100, &track(&longest, r#""eighth""#, "null")),
            Path::new(""),
        )?;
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
        assert!(matches!(
            from_json(&extra, Path::new("")),
            Err(StorageError::Json(_))
        ));
        assert!(matches!(
            from_json("{ not json", Path::new("")),
            Err(StorageError::Json(_))
        ));
        let unknown_name = file_with(100, &track("X", r#""thirtysecond""#, "null"));
        assert!(matches!(
            from_json(&unknown_name, Path::new("")),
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
        assert!(from_json(&nested, Path::new("")).is_err());
    }

    #[test]
    fn a_file_without_an_equalizer_is_flat() -> Result<(), Box<dyn Error>> {
        let text = file_with(100, &track("X", r#""eighth""#, "null"));
        assert!(!text.contains("eq"));
        assert!(from_json(&text, Path::new(""))?.master.eq.is_flat());
        Ok(())
    }

    #[test]
    fn a_partial_equalizer_fills_in_flat_bands() -> Result<(), Box<dyn Error>> {
        let text = r#"{ "version": 1, "bpm": 100, "eq": { "mid": 4 }, "tracks": [] }"#;
        assert_eq!(
            from_json(text, Path::new(""))?.master.eq,
            EqChoice::new(0, 4, 0)
        );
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
            from_json(&with(-12, 12), Path::new(""))?.master.eq,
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
        let model = from_json(text, Path::new(""))?;
        assert_eq!(model.master, StripChoice::new(100, EqChoice::new(-3, 0, 6)));
        let row = model.rows.first().ok_or("no track")?;
        assert_eq!(row.strip, StripChoice::default());
        assert!(row.strip.is_neutral());
        assert_eq!(row.sound, SoundChoice::builtin(1));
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
        let model = from_json(
            &with_track(r#""volume": 0, "eq": { "high": -12 }"#),
            Path::new(""),
        )?;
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
        assert_eq!(from_json(full, Path::new(""))?.master.volume, Volume::FULL);
        Ok(())
    }

    /// What every model that `from_json` hands out must satisfy.
    fn assert_valid(model: &Model) -> Result<(), proptest::test_runner::TestCaseError> {
        use proptest::prop_assert;
        prop_assert!(model.rows.len() <= MAX_TRACKS);
        for row in &model.rows {
            prop_assert!(row.cell.len().get() <= MAX_CELL_LEN);
            prop_assert!(row.sound.variant <= row.instrument.sounds().last());
        }
        Ok(())
    }

    /// A valid file with several features in use, to mutate.
    fn valid_text() -> Result<String, StorageError> {
        to_json(&tuplet_model()?, Path::new(""))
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
        use proptest::prelude::{Strategy, prop_oneof};
        use proptest::sample::select;
        let step = prop_oneof![
            4 => select(&StepChoice::PRESETS),
            1 => (TUPLET_RANGE, TUPLET_RANGE)
                .prop_map(|(strokes, beats)| StepChoice::Tuplet { strokes, beats }),
        ];
        let choice = prop_oneof![
            (0_usize..100).prop_map(SoundChoice::builtin),
            "/[a-z0-9_ -]{1,10}(/[a-z0-9_ -]{1,10}){0,2}\\.wav"
                .prop_map(|path| SoundChoice::file(PathBuf::from(path))),
        ];
        let kit = select(&Instrument::ALL).prop_map(TrackInstrument::from);
        let sound = (
            "[A-Za-z0-9éß\"]{1,14}",
            select(&Instrument::ALL),
            0.0..=1.0,
            proptest::option::of("/[a-z0-9_ -]{1,10}\\.wav"),
        )
            .prop_filter_map(
                "a sound",
                |(name, start, share, file): (String, Instrument, f64, Option<String>)| {
                    let mut design = Kit::shipped().start(start);
                    for knob in design.knobs() {
                        let (low, high) = (*knob.range.start(), *knob.range.end());
                        *knob.value = (low + (high - low) * share).min(high);
                    }
                    Some(MadeSound {
                        name: Name::new(&name).ok()?,
                        use_preset_name: false,
                        design,
                        file: file.map(PathBuf::from),
                        key: start.key(),
                        articulation: Some(start.default_stroke()),
                    })
                },
            );
        let made = (
            "[A-Za-z0-9éß\"]{1,14}",
            select(&Tint::ALL),
            35_u8..=81,
            proptest::collection::vec(sound, 1..=SoundList::MAX),
        )
            .prop_filter_map(
                "an instrument",
                |(name, tint, key, mut sounds): (String, Tint, u8, Vec<MadeSound>)| {
                    sounds.first_mut()?.key = PercussionKey::new(key)?;
                    Some(TrackInstrument::from(Arc::new(MadeInstrument {
                        name: Name::new(&name).ok()?,
                        tint,
                        sounds: SoundList::new(sounds).ok()?,
                    })))
                },
            );
        (
            prop_oneof![kit, made],
            proptest::collection::vec(select(&Step::ALL), 1..=MAX_CELL_LEN),
            step,
            proptest::option::of((20_u16..=400).prop_map(Tempo::clamped)),
            choice,
            any_strip(),
        )
            .prop_filter_map(
                "a valid row",
                |(instrument, steps, step, own_bpm, sound, strip)| {
                    let cell = Cell::new(steps).ok()?;
                    let mut row = TrackRow::from_cell(instrument.clone(), cell, step);
                    row.own_bpm = own_bpm;
                    row.sound = sound;
                    // Brings a built-in sound into the instrument's range.
                    row.set_instrument(instrument);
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
            let model = Model {
                rows,
                bpm: Tempo::clamped(bpm),
                swing: Swing::Straight,
                master,
            };
            let text = to_json(&model, Path::new(""))?;
            proptest::prop_assert_eq!(from_json(&text, Path::new(""))?, model);
        }

        #[test]
        fn arbitrary_text_never_panics(text in ".{0,300}") {
            if let Ok(model) = from_json(&text, Path::new("")) {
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
            let mut chars: Vec<char> = valid_text()?.chars().collect();
            for (at, kind, character) in edits {
                let position = at % (chars.len() + 1);
                match kind {
                    0 => chars.insert(position, character),
                    1 => {
                        if let Some(slot) = chars.get_mut(position) {
                            *slot = character;
                        }
                    }
                    _ if position < chars.len() => { chars.remove(position); }
                    _ => {}
                }
            }
            let text: String = chars.into_iter().collect();
            if let Ok(model) = from_json(&text, Path::new("")) {
                assert_valid(&model)?;
            }
        }
    }

    // ---- saving to disk and where sounds are -----------------------------------

    /// A model whose first track plays the file at `sound`.
    fn model_with_sound(sound: PathBuf) -> Model {
        let mut model = four_tracks();
        model.set_sound(0, SoundChoice::file(sound));
        model
    }

    /// The `"file"` text of the first track's sound in the JSON of `model`.
    fn file_text(model: &Model, dir: &Path) -> Result<String, Box<dyn Error>> {
        let text = to_json(model, dir)?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        let file = value
            .pointer("/tracks/0/sound/file")
            .and_then(serde_json::Value::as_str)
            .ok_or("no file")?;
        Ok(file.to_owned())
    }

    #[test]
    fn saving_leaves_no_temporary_file_and_replaces_the_old_text() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("kept.json");
        std::fs::write(&path, "old")?;
        save(&path, &Model::default())?;
        assert_eq!(load(&path)?, Model::default());
        let mut names = Vec::new();
        for entry in std::fs::read_dir(directory.path())? {
            names.push(entry?.file_name());
        }
        assert_eq!(names, [std::ffi::OsString::from("kept.json")]);
        Ok(())
    }

    #[test]
    fn save_and_save_as_replace_the_pattern_without_changing_an_open_copy()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.json");
        let mut original = four_tracks();
        original.bpm = Tempo::new(101)?;
        let mut edited = original.clone();
        edited.bpm = Tempo::new(73)?;

        for expected in [Some(&original), None] {
            save(&path, &original)?;
            let before = std::fs::read_to_string(&path)?;
            let reader = std::fs::File::open(&path)?;
            save_document(&path, &edited, expected)?;
            assert_eq!(std::io::read_to_string(reader)?, before);
            assert_eq!(load(&path)?.bpm, Tempo::new(73)?);
        }
        Ok(())
    }

    #[test]
    fn a_save_that_fails_leaves_the_target_and_no_temporary_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // A folder cannot be replaced by a file.
        let target = directory.path().join("folder");
        std::fs::create_dir(&target)?;
        assert!(matches!(
            save(&target, &Model::default()),
            Err(StorageError::Io(_))
        ));
        assert!(target.is_dir());
        // Nor can a file be made in a folder that is not there.
        let missing = directory.path().join("no").join("kept.json");
        assert!(matches!(
            save(&missing, &Model::default()),
            Err(StorageError::Io(_))
        ));
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        // A path with no file name has nowhere to go.
        assert!(matches!(
            save(Path::new("/"), &Model::default()),
            Err(StorageError::Io(_))
        ));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_sound_path_that_is_not_text_is_a_typed_error_and_nothing_is_written()
    -> Result<(), Box<dyn Error>> {
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/sounds/\xff.wav"));
        let model = model_with_sound(odd.clone());
        assert!(
            matches!(to_json(&model, Path::new("")), Err(StorageError::SoundPath(SoundPathError::NotText(path))) if path == odd)
        );
        // Also when it lies inside the folder of the pattern file.
        let directory = tempfile::tempdir()?;
        let inside = directory
            .path()
            .join(std::ffi::OsStr::from_bytes(b"\xff.wav"));
        let model = model_with_sound(inside);
        let target = directory.path().join("kept.json");
        let recovery = crate::recovery::prepare(Some(target.clone())).copy;
        assert!(!recovery.can_offer(&model));
        let error = save(&target, &model).err().ok_or("it saved")?;
        assert!(matches!(error, StorageError::SoundPath(_)), "{error:?}");
        assert!(error.to_string().contains("not text"), "{error}");
        assert!(!target.exists());
        Ok(())
    }

    #[test]
    fn a_sound_inside_the_pattern_folder_is_saved_relative_to_it() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let dir = directory.path();
        let inside = model_with_sound(dir.join("sounds").join("kick.wav"));
        assert_eq!(file_text(&inside, dir)?, "sounds/kick.wav");
        let beside = model_with_sound(dir.join("kick.wav"));
        assert_eq!(file_text(&beside, dir)?, "kick.wav");

        // Anywhere else, and the folder itself, keep their absolute path.
        let elsewhere = model_with_sound(PathBuf::from("/elsewhere/kick.wav"));
        assert_eq!(file_text(&elsewhere, dir)?, "/elsewhere/kick.wav");
        let itself = model_with_sound(dir.to_owned());
        assert_eq!(file_text(&itself, dir)?, dir.to_str().ok_or("path")?);
        // A pattern file in a folder that is not known has nothing to be relative to.
        assert_eq!(
            file_text(&inside, Path::new(""))?,
            dir.join("sounds/kick.wav").to_str().ok_or("path")?
        );
        Ok(())
    }

    #[test]
    fn a_pattern_folder_can_be_moved_with_its_sounds() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        std::fs::create_dir(&first)?;
        std::fs::create_dir(&second)?;
        let model = model_with_sound(first.join("sounds").join("kick.wav"));
        let path = first.join("kept.json");
        save(&path, &model)?;
        assert_eq!(load(&path)?, model);

        // The same text, found in another folder, points at the sound there.
        let moved = from_json(&std::fs::read_to_string(&path)?, &second)?;
        assert_eq!(
            moved.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::file(second.join("sounds").join("kick.wav")))
        );
        Ok(())
    }

    /// The sound file of the first track, with every link resolved.
    #[cfg(unix)]
    fn first_sound_file(model: &Model) -> Result<PathBuf, Box<dyn Error>> {
        let path = model.rows.first().and_then(|row| row.sound.file.as_ref());
        Ok(std::fs::canonicalize(path.ok_or("no sound file")?)?)
    }

    /// A pattern in `songs`, a link to it in `shortcuts`, and the folder of both.
    #[cfg(unix)]
    fn linked_pattern() -> Result<(tempfile::TempDir, PathBuf, PathBuf), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let songs = directory.path().join("songs");
        let shortcuts = directory.path().join("shortcuts");
        std::fs::create_dir(&songs)?;
        std::fs::create_dir(&shortcuts)?;
        let real = songs.join("practice.json");
        let link = shortcuts.join("practice.json");
        save(&real, &Model::default())?;
        std::os::unix::fs::symlink(&real, &link)?;
        Ok((directory, real, link))
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_link_writes_sound_paths_for_the_real_file() -> Result<(), Box<dyn Error>> {
        let (_directory, real, link) = linked_pattern()?;
        // No sound file is chosen yet.
        assert!(first_sound_file(&load(&link)?).is_err());
        // The sound is next to the link, not next to the real file.
        let hit = link.with_file_name("kick.wav");
        std::fs::write(&hit, "")?;
        let mut model = four_tracks();
        model.set_sound(0, SoundChoice::file(hit.clone()));
        save(&link, &model)?;
        assert!(std::fs::symlink_metadata(&link)?.is_symlink());
        let hit = std::fs::canonicalize(hit)?;
        assert_eq!(first_sound_file(&load(&real)?)?, hit);
        assert_eq!(first_sound_file(&load(&link)?)?, hit);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn loading_through_a_link_finds_sounds_next_to_the_real_file() -> Result<(), Box<dyn Error>> {
        let (_directory, real, link) = linked_pattern()?;
        let hit = real.with_file_name("kick.wav");
        std::fs::write(&hit, "")?;
        let mut model = four_tracks();
        model.set_sound(0, SoundChoice::file(hit.clone()));
        save(&real, &model)?;
        assert_eq!(
            first_sound_file(&load(&link)?)?,
            std::fs::canonicalize(hit)?
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn comparing_through_a_link_uses_the_target_folder() -> Result<(), Box<dyn Error>> {
        let (_directory, real, link) = linked_pattern()?;
        let expected = model_with_sound("kick.wav".into());
        save(&link, &expected)?;
        assert!(!holds_something_else(&link, &expected)?);

        // A different file with the same name beside the shortcut.
        let changed = model_with_sound(link.with_file_name("kick.wav"));
        save(&real, &changed)?;
        assert!(holds_something_else(&link, &expected)?);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn saving_through_a_link_to_a_missing_file_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let link = directory.path().join("shortcut.json");
        std::os::unix::fs::symlink(directory.path().join("practice.json"), &link)?;
        let error = save(&link, &Model::default()).err().ok_or("it was saved")?;
        assert!(matches!(error, StorageError::Io(_)), "{error}");
        assert!(std::fs::symlink_metadata(&link)?.is_symlink());
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        Ok(())
    }

    /// The default pattern with an instrument of two sounds on its first track:
    /// the second plays `file`, and is chosen.
    fn model_with_named_file(file: PathBuf) -> Result<Model, Box<dyn Error>> {
        let mut model = four_tracks();
        let mut made = crate::fixtures::shaker()?;
        made.sounds.add_file(file, 0);
        let row = model.rows.first_mut().ok_or("no row")?;
        row.set_instrument(Arc::new(made));
        row.sound = SoundChoice::builtin(1);
        Ok(model)
    }

    #[test]
    fn a_file_of_a_sound_is_saved_like_that_of_a_track() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("first");
        let second = directory.path().join("second");
        std::fs::create_dir(&first)?;
        let model = model_with_named_file(first.join("sounds").join("clap.wav"))?;
        let path = first.join("kept.json");
        save(&path, &model)?;
        let text = std::fs::read_to_string(&path)?;
        assert!(text.contains(r#""file": "sounds/clap.wav""#), "{text}");
        assert_eq!(load(&path)?, model);
        assert!(!holds_something_else(&path, &model)?);
        // The folder can be moved with its sounds.
        std::fs::rename(&first, &second)?;
        let moved = model_with_named_file(second.join("sounds").join("clap.wav"))?;
        assert_eq!(load(&second.join("kept.json"))?, moved);
        // Elsewhere it keeps its whole path.
        let elsewhere = directory.path().join("clap.wav");
        let model = model_with_named_file(elsewhere.clone())?;
        let text = to_json(&model, &second)?;
        let value: serde_json::Value = serde_json::from_str(&text)?;
        let written = value.pointer("/tracks/0/instrument/sounds/1/file");
        assert_eq!(
            written.and_then(serde_json::Value::as_str),
            elsewhere.to_str()
        );
        Ok(())
    }

    #[test]
    fn a_way_out_of_the_folder_and_a_byte_order_mark_are_read_back() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("kept.json");
        // It starts with the folder of the pattern, and leaves it.
        let sound = directory.path().join("..").join("kick.wav");
        let model = model_with_sound(sound);
        save(&path, &model)?;
        assert_eq!(load(&path)?, model);
        let text = std::fs::read_to_string(&path)?;
        std::fs::write(&path, format!("\u{FEFF}{text}"))?;
        assert_eq!(load(&path)?, model);
        Ok(())
    }

    #[test]
    fn a_file_of_a_sound_may_not_leave_the_pattern_folder() -> Result<(), Box<dyn Error>> {
        let text = to_json(&model_with_named_file("/clap.wav".into())?, Path::new(""))?;
        for path in ["../clap.wav", ""] {
            let text = text.replace("/clap.wav", path);
            let message = invalid_message(&text)?;
            assert!(
                message.starts_with("track 1: the sound path"),
                "{path}: {message}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_file_of_a_sound_that_is_not_text_is_not_saved() -> Result<(), Box<dyn Error>> {
        use std::os::unix::ffi::OsStrExt;
        let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/sounds/\xff.wav"));
        let error = to_json(&model_with_named_file(odd)?, Path::new(""));
        assert!(matches!(error, Err(StorageError::SoundPath(_))));
        Ok(())
    }

    #[test]
    fn a_sound_path_may_not_leave_the_pattern_folder() -> Result<(), Box<dyn Error>> {
        let with_file = |path: &str| {
            file_with(
                100,
                &format!(
                    r#"{{ "instrument": "kick", "cell": "X", "step": "eighth", "sound": {{ "file": "{path}" }} }}"#
                ),
            )
        };
        for path in ["../kick.wav", "a/../../kick.wav", "./kick.wav", ""] {
            let message = invalid_message(&with_file(path))?;
            assert!(
                message.starts_with("track 1: the sound path"),
                "{path}: {message}"
            );
        }
        // Inside is fine, and an old absolute path still loads as it was.
        let model = from_json(&with_file("a/b.wav"), Path::new("/music"))?;
        assert_eq!(
            model.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::file(PathBuf::from("/music/a/b.wav")))
        );
        let model = from_json(&with_file("/old/kick.wav"), Path::new("/music"))?;
        assert_eq!(
            model.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::file(PathBuf::from("/old/kick.wav")))
        );
        Ok(())
    }

    #[test]
    fn saving_refuses_any_pattern_the_reader_would_reject() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("practice.json");
        let mut good = four_tracks();
        good.set_notation(0, &"X".repeat(MAX_CELL_LEN));
        save(&path, &good)?;
        let bytes = std::fs::read(&path)?;
        assert_eq!(load(&path)?, good);

        let refuses = |model: &Model| -> Result<(), Box<dyn Error>> {
            assert!(matches!(save(&path, model), Err(StorageError::Invalid(_))));
            assert_eq!(std::fs::read(&path)?, bytes);
            Ok(())
        };
        let mut model = good.clone();
        let first = model.rows.first_mut().ok_or("missing first track")?;
        first.cell = "X".repeat(MAX_CELL_LEN + 1).parse()?;
        refuses(&model)?;
        for strokes in [0, 33] {
            let mut model = good.clone();
            model.rows.first_mut().ok_or("missing first track")?.step =
                StepChoice::Tuplet { strokes, beats: 1 };
            refuses(&model)?;
        }
        let mut model = good.clone();
        let row = model.rows.first().ok_or("missing track")?.clone();
        model.rows.resize(MAX_TRACKS + 1, row);
        refuses(&model)?;
        let mut model = good.clone();
        model.rows.first_mut().ok_or("missing first track")?.sound = SoundChoice::builtin(999);
        refuses(&model)?;
        let mut model = good.clone();
        crate::fixtures::row_mut(&mut model, 1)?.strip.eq.low = -13;
        let session = directory.path().join(session::FILE_NAME);
        session::write(&session, &good, None)?;
        let saved = std::fs::read(&session)?;
        for result in [save(&path, &model), session::write(&session, &model, None)] {
            assert!(matches!(result, Err(StorageError::Invalid(why))
                if why == "track 2: equalizer low -13 dB is not between -12 and 12 dB"));
        }
        assert_eq!(std::fs::read(&session)?, saved);
        assert_eq!(std::fs::read(&path)?, bytes);
        let mut model = good;
        model.master.eq.high = 13;
        refuses(&model)?;
        Ok(())
    }

    #[test]
    fn oversized_files_and_invalid_sound_paths_leave_the_previous_file_intact()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("practice.json");
        let recovery = crate::recovery::prepare(Some(directory.path().join("recovery.json"))).copy;
        let good = four_tracks();
        let session = directory.path().join(session::FILE_NAME);
        assert!(session::can_keep_draft(&session, &good));
        save(&path, &good)?;
        for sound in [
            "../kick.wav".to_owned(),
            "x".repeat(usize::try_from(MAX_PATTERN_BYTES)?),
        ] {
            let model = model_with_sound(sound.into());
            assert!(!recovery.can_offer(&model));
            assert!(!session::can_keep_draft(&session, &model));
            assert!(save(&path, &model).is_err());
            assert_eq!(load(&path)?, good);
        }
        Ok(())
    }

    #[test]
    fn a_file_may_be_as_long_as_the_reader_takes() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("practice.json");
        let longest = " ".repeat(usize::try_from(MAX_PATTERN_BYTES)?);
        check_size(longest.len())?;
        write_exact(&path, longest.as_bytes())?;
        // It is read, and only then found to be no pattern.
        assert!(matches!(load(&path), Err(StorageError::Json(_))));
        Ok(())
    }

    #[test]
    fn duplicate_sound_names_cannot_replace_a_pattern_or_session() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let pattern = directory.path().join("practice.json");
        let session = directory.path().join(session::FILE_NAME);
        let mut model = four_tracks();
        save(&pattern, &model)?;
        session::write(&session, &model, None)?;
        let saved = std::fs::read(&pattern)?;
        let resumed = std::fs::read(&session)?;

        // Two separate edits can both have chosen a name that was free.
        let mut made = crate::fixtures::shaker()?;
        let second = made.sounds.add_like(0).ok_or("no second sound")?;
        made.sounds.get_mut(second).name = made.sounds.get(0).name.clone();
        crate::fixtures::row_mut(&mut model, 0)?.set_instrument(Arc::new(made));
        for result in [
            save(&pattern, &model),
            session::write(&session, &model, None),
        ] {
            assert!(
                matches!(result, Err(StorageError::Invalid(why)) if why.contains("two sounds"))
            );
        }
        assert_eq!(std::fs::read(&pattern)?, saved);
        assert_eq!(std::fs::read(&session)?, resumed);
        Ok(())
    }

    #[test]
    fn a_relative_wav_in_memory_cannot_be_redirected_by_saving_elsewhere()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("practice.json");
        let session = directory.path().join(session::FILE_NAME);
        let relative = Path::new("samples").join("chick.wav");
        let mut model = model_with_sound(relative.clone());
        model.make_instrument(1, &|_| false);
        assert!(model.add_sound_file(1, &relative));
        save(&path, &model)?;
        session::write(&session, &model, None)?;

        let before = std::path::absolute(relative)?;
        for read in [
            load(&path)?,
            session::read(&session)?.ok_or("no session")?.model,
        ] {
            assert_eq!(
                read.rows.first().and_then(|row| row.sound.file.as_deref()),
                Some(before.as_path())
            );
            let made = read.made_of(1).ok_or("no instrument")?;
            let file = made.sounds.iter().find_map(|s| s.file.as_deref());
            assert_eq!(file, Some(before.as_path()));
        }
        assert!(!holds_something_else(&path, &model)?);
        Ok(())
    }

    #[test]
    fn relative_pattern_paths_keep_sound_paths_stable_and_detect_external_edits()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir_in(".")?;
        let folder = directory.path().file_name().ok_or("no directory name")?;
        let path = Path::new(".").join(folder).join("practice.json");
        let text = file_with(
            100,
            r#"{"instrument":"kick","cell":"X","step":"sixteenth","sound":{"file":"kick.wav"}}"#,
        );
        std::fs::write(&path, &text)?;
        let expected = load(&path)?;
        assert!(!holds_something_else(&path, &expected)?);
        std::fs::write(&path, text.replace("100", "120"))?;
        assert!(holds_something_else(&path, &expected)?);

        save(&path, &expected)?;
        let plain = Path::new(folder).join("practice.json");
        assert_eq!(load(&plain)?, expected);
        save(&plain, &expected)?;
        let base = std::path::absolute(folder)?;
        assert_eq!(file_text(&load(&plain)?, &base)?, "kick.wav");

        let session = Path::new(".").join(folder).join(session::FILE_NAME);
        session::write(&session, &expected, None)?;
        assert_eq!(
            session::read(&session)?.ok_or("no session")?.model,
            expected
        );
        Ok(())
    }
}

#[cfg(test)]
mod swing_tests {
    use super::*;
    use crate::fixtures::{four_tracks, row_mut};
    use crate::recovery;
    use std::error::Error;
    use syzygy_engine::Beats;

    type TestResult = Result<(), Box<dyn Error>>;

    #[test]
    fn swing_preserves_follow_and_fixed_choices_through_the_next_edit() -> TestResult {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pattern.json");
        let draft = dir.path().join("session.json");
        let copy = dir.path().join("recovery.json");
        let mut model = four_tracks();
        let original = to_json(&model, dir.path())?;
        assert!(!original.contains("swing"));
        let old = from_json(&original, dir.path())?;
        assert_eq!(old.swing, Swing::Straight);
        assert!(old.rows.iter().all(|track| track.swing.is_none()));
        row_mut(&mut model, 1)?.swing = Some(Swing::Straight);
        assert_ne!(model, old);
        assert_eq!(model.pattern(), old.pattern());
        save(&path, &model)?;
        let text = std::fs::read_to_string(&path)?;
        assert!(text.contains("\"version\": 5"));
        assert!(text.contains("\"swing\": \"straight\""));
        assert!(holds_something_else(&path, &old)?);
        row_mut(&mut model, 1)?.swing = None;
        model.swing = Swing::Sixteenth(SwingAmount::DEFAULT);
        assert_ne!(model, old);
        assert!(to_json(&model, dir.path())?.contains("\"version\": 5"));
        row_mut(&mut model, 1)?.swing = Some(Swing::Straight);
        row_mut(&mut model, 2)?.swing = Some(model.swing);
        row_mut(&mut model, 3)?.swing = Some(Swing::Eighth(SwingAmount::TRIPLET));
        save(&path, &model)?;
        session::write(&draft, &model, None)?;
        let recovered = || match recovery::read(&copy) {
            recovery::Found::Pattern(model) => Some(model),
            recovery::Found::Nothing | recovery::Found::Kept(_) | recovery::Found::Blocked => None,
        };
        assert_eq!(recovered(), None);
        recovery::write(&copy, &model)?;
        for mut opened in [
            load(&path)?,
            session::read(&draft)?.ok_or("no draft")?.model,
            recovered().ok_or("missing recovery")?,
        ] {
            assert_eq!(opened, model);
            opened.swing = Swing::Sixteenth(SwingAmount::new(75).ok_or("amount")?);
            let at: Vec<_> = opened
                .pattern()
                .tracks
                .iter()
                .filter_map(|track| track.step_time(1))
                .collect();
            assert_eq!(
                at,
                [
                    Beats::new(3, 8),
                    Beats::new(1, 4),
                    Beats::new(3, 10),
                    Beats::new(1, 3)
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn swing_round_trips_every_amount_on_both_controls() -> TestResult {
        let dir = tempfile::tempdir()?;
        let mut model = four_tracks();
        let amounts = SwingAmount::RANGE
            .map(|number| SwingAmount::new(number).ok_or("amount"))
            .chain(ExactRatio::ALL.map(|ratio| Ok(SwingAmount::Exact(ratio))));
        for amount in amounts {
            let amount = amount?;
            for (pattern, own) in [
                (Swing::Eighth(amount), Swing::Sixteenth(amount)),
                (Swing::Sixteenth(amount), Swing::Eighth(amount)),
            ] {
                model.swing = pattern;
                row_mut(&mut model, 0)?.swing = Some(own);
                row_mut(&mut model, 1)?.swing = Some(Swing::Straight);
                let text = to_json(&model, dir.path())?;
                assert_eq!(from_json(&text, dir.path())?, model);
            }
        }
        Ok(())
    }

    #[test]
    fn swing_range_endpoints_reopen_in_patterns_and_sessions() -> TestResult {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("pattern.json");
        let draft = dir.path().join("session.json");
        let mut model = four_tracks();
        for (global, own) in [(51, 75), (75, 51)] {
            model.swing = Swing::Eighth(SwingAmount::new(global).ok_or("global")?);
            row_mut(&mut model, 0)?.swing =
                Some(Swing::Sixteenth(SwingAmount::new(own).ok_or("own")?));
            save(&path, &model)?;
            session::write(&draft, &model, None)?;
            assert_eq!(load(&path)?, model);
            assert_eq!(
                session::read(&draft)?.ok_or("missing session")?.model,
                model
            );
        }
        Ok(())
    }

    #[test]
    fn swing_requires_its_version_and_a_valid_amount() {
        for (version, percent, why) in [
            (4, 60, "swing needs pattern version 5 or later"),
            (5, 50, "swing 50% is outside 51 to 75%"),
            (5, 76, "swing 76% is outside 51 to 75%"),
        ] {
            let field = format!(r#""swing":{{"eighth":{{"percent":{percent}}}}}"#);
            for (extra, track, prefix) in [
                (format!("{field},"), String::new(), ""),
                (String::new(), format!("{field},"), "track 1: "),
            ] {
                let text = format!(
                    r#"{{"version":{version},{extra}"bpm":100,"tracks":[{{{track}"instrument":"kick","cell":"X","step":"eighth"}}]}}"#
                );
                let result = from_json(&text, Path::new(""));
                assert!(
                    matches!(&result, Err(StorageError::Invalid(s)) if s == &format!("{prefix}{why}")),
                    "{result:?}"
                );
            }
        }
        assert!(matches!(
            from_json(r#"{"version":6}"#, Path::new("")),
            Err(StorageError::UnsupportedVersion(6))
        ));
    }
}
