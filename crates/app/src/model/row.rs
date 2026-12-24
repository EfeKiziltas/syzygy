//! One track as the user edits it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use syzygy_engine::{Cell, Step, StepDuration, Tempo, Track};

use super::{StripChoice, TUPLET_RANGE};
use crate::files::display_name;
use crate::instrument::{OwnSound, TrackInstrument, Voice};

/// Names a track row for as long as the app runs.
///
/// A row keeps its name when rows above it are removed, so what the window
/// remembers about a row (an open equalizer, a scroll position) stays with
/// it, and so does what the audio remembers about its track. It is not saved
/// to files and not part of what makes two rows equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RowId(u64);

impl RowId {
    /// A name nobody has had before.
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The name as a number, for the audio side.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// How long each step of a track lasts, as the user picks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepChoice {
    /// One beat (`1/4`).
    Quarter,
    /// Half a beat (`1/8`).
    Eighth,
    /// A third of a beat (`1/8 triplet`).
    EighthTriplet,
    /// A quarter of a beat (`1/16`).
    Sixteenth,
    /// `strokes` evenly spaced steps in the space of `beats` beats.
    Tuplet {
        /// How many steps fit...
        strokes: u64,
        /// ...in this many beats.
        beats: u64,
    },
}

impl StepChoice {
    /// The fixed choices, in the order a menu shows them.
    pub const PRESETS: [Self; 4] = [
        Self::Quarter,
        Self::Eighth,
        Self::EighthTriplet,
        Self::Sixteenth,
    ];

    /// The tuplet a menu starts with when the user picks "Tuplet".
    pub const DEFAULT_TUPLET: Self = Self::Tuplet {
        strokes: 5,
        beats: 4,
    };

    /// The text shown for this choice, such as `1/8 triplet` or `5 over 4`.
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Quarter => "1/4".to_owned(),
            Self::Eighth => "1/8".to_owned(),
            Self::EighthTriplet => "1/8 triplet".to_owned(),
            Self::Sixteenth => "1/16".to_owned(),
            Self::Tuplet { strokes, beats } => format!("{strokes} over {beats}"),
        }
    }

    /// The engine duration of one step. Tuplet numbers are clamped to 1 to 32.
    #[must_use]
    pub fn duration(self) -> StepDuration {
        match self {
            Self::Quarter => StepDuration::QUARTER,
            Self::Eighth => StepDuration::EIGHTH,
            Self::EighthTriplet => StepDuration::EIGHTH_TRIPLET,
            Self::Sixteenth => StepDuration::SIXTEENTH,
            Self::Tuplet { strokes, beats } => {
                let strokes = strokes.clamp(*TUPLET_RANGE.start(), *TUPLET_RANGE.end());
                let beats = beats.clamp(*TUPLET_RANGE.start(), *TUPLET_RANGE.end());
                // Both numbers are at least 1, so this cannot fail; the
                // fallback only keeps the function free of `unwrap`.
                StepDuration::tuplet(strokes, beats).unwrap_or(StepDuration::SIXTEENTH)
            }
        }
    }
}

/// Which sound a track plays.
///
/// It belongs to the track, not to the instrument: changing a row's
/// instrument keeps the choice, so "variant 2" simply becomes the new
/// instrument's third sound and a loaded file stays loaded. An instrument
/// with fewer sounds gives its last one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundChoice {
    /// One of the instrument's own sounds, by its place in
    /// [`sound_names`](TrackInstrument::sound_names), counted from 0.
    Builtin(usize),
    /// A WAV file the user picked.
    Custom(PathBuf),
}

impl Default for SoundChoice {
    /// The instrument's first sound.
    fn default() -> Self {
        Self::Builtin(0)
    }
}

impl SoundChoice {
    /// The text shown for this choice: a sound's name such as "Deep", or a file's name.
    #[must_use]
    pub fn label(&self, instrument: &TrackInstrument) -> String {
        match self {
            Self::Builtin(variant) => {
                let names = instrument.sound_names();
                let name = names.get(*variant).or(names.last());
                name.copied().unwrap_or_default().to_owned()
            }
            Self::Custom(path) => display_name(path),
        }
    }

    /// This choice for `instrument`: a sound of its own that it does not have
    /// becomes its last one.
    pub(super) fn within(self, instrument: &TrackInstrument) -> Self {
        match self {
            Self::Builtin(variant) => Self::Builtin(variant.min(instrument.last_sound())),
            custom @ Self::Custom(_) => custom,
        }
    }
}

/// One limb in the editor: what the engine needs, plus the text being typed.
#[derive(Debug, Clone)]
pub struct TrackRow {
    /// Who this row is, whatever its place in the list. Not part of equality.
    pub id: RowId,
    /// The instrument this row plays.
    pub instrument: TrackInstrument,
    /// The steps that loop forever.
    pub cell: Cell,
    /// How long each step lasts.
    pub step: StepChoice,
    /// The text in the notation field; kept equal to `cell` unless it is invalid.
    pub notation: String,
    /// Why `notation` could not be understood, if it could not.
    pub notation_error: Option<String>,
    /// This track's own tempo in beats per minute, or `None` to follow the master tempo.
    pub own_bpm: Option<Tempo>,
    /// The sound this track plays.
    pub sound: SoundChoice,
    /// This track's volume and equalizer.
    pub strip: StripChoice,
    /// The track is silent. Its volume is kept.
    pub muted: bool,
    /// The track is soloed: while any track is, only soloed tracks sound.
    pub solo: bool,
}

impl PartialEq for TrackRow {
    /// Rows are equal when they say the same thing; their [`RowId`] is not compared.
    fn eq(&self, other: &Self) -> bool {
        // Every field by its name, so that a new one cannot be forgotten here.
        let Self {
            id: _,
            instrument,
            cell,
            step,
            notation,
            notation_error,
            own_bpm,
            sound,
            strip,
            muted,
            solo,
        } = self;
        *instrument == other.instrument
            && *cell == other.cell
            && *step == other.step
            && *notation == other.notation
            && *notation_error == other.notation_error
            && *own_bpm == other.own_bpm
            && *sound == other.sound
            && *strip == other.strip
            && *muted == other.muted
            && *solo == other.solo
    }
}

impl TrackRow {
    /// Builds a row from notation text such as `X..x`, or `None` if it is invalid.
    #[must_use]
    pub fn from_notation(
        instrument: impl Into<TrackInstrument>,
        notation: &str,
        step: StepChoice,
    ) -> Option<Self> {
        let cell = notation.parse().ok()?;
        Some(Self::from_cell(instrument, cell, step))
    }

    /// Builds a fresh row from a playable cell and fills in its notation for the editor.
    #[must_use]
    pub fn from_cell(instrument: impl Into<TrackInstrument>, cell: Cell, step: StepChoice) -> Self {
        Self {
            id: RowId::next(),
            instrument: instrument.into(),
            notation: cell.to_string(),
            cell,
            step,
            notation_error: None,
            own_bpm: None,
            sound: SoundChoice::default(),
            strip: StripChoice::default(),
            muted: false,
            solo: false,
        }
    }

    /// Changes the instrument and keeps the choice of sound as far as the new
    /// one has it (see [`SoundChoice`]).
    pub fn set_instrument(&mut self, instrument: impl Into<TrackInstrument>) {
        self.instrument = instrument.into();
        self.sound = std::mem::take(&mut self.sound).within(&self.instrument);
    }

    /// What this row sounds like.
    #[must_use]
    pub fn voice(&self) -> Voice {
        match &self.sound {
            SoundChoice::Builtin(variant) => self.instrument.voice(*variant),
            SoundChoice::Custom(path) => Voice::File(path.clone()),
        }
    }

    /// The synthesised sound that is heard while a file of this row cannot be
    /// loaded: that of the chosen sound, or of the first for a file of the track.
    #[must_use]
    pub fn stand_in(&self) -> OwnSound {
        self.instrument.own_sound(self.own_place())
    }

    /// The place of the instrument's sound that the row goes by: the chosen one,
    /// or the first when it plays a file of its own.
    pub(super) fn own_place(&self) -> usize {
        match self.sound {
            SoundChoice::Builtin(variant) => variant,
            SoundChoice::Custom(_) => 0,
        }
    }

    /// The name of this row's sound, as shown in its drop-down.
    #[must_use]
    pub fn sound_label(&self) -> String {
        self.sound.label(&self.instrument)
    }

    /// How long one step lasts, in master beats.
    ///
    /// A track that follows the master tempo uses its plain step duration. A
    /// track with its own tempo gets that duration converted to master beats.
    /// If the conversion overflows, this falls back to the plain duration, so
    /// the music never breaks.
    #[must_use]
    pub fn effective_step(&self, master: Tempo) -> StepDuration {
        let plain = self.step.duration();
        self.own_bpm
            .and_then(|own| plain.at_tempo(own, master))
            .unwrap_or(plain)
    }

    /// The engine track this row stands for, under the master tempo `master`.
    #[must_use]
    pub fn to_track(&self, master: Tempo) -> Track {
        Track {
            part: (&self.instrument).into(),
            cell: self.cell.clone(),
            step: self.effective_step(master),
        }
    }

    /// Replaces the cell and rewrites the notation text to match.
    pub(super) fn set_cell(&mut self, cell: Cell) {
        self.notation = cell.to_string();
        self.notation_error = None;
        self.cell = cell;
    }

    /// Changes the steps with `edit`, ignoring the result if it would be empty.
    pub(super) fn edit_steps(&mut self, edit: impl FnOnce(&mut Vec<Step>)) {
        let mut steps = self.cell.steps().to_vec();
        edit(&mut steps);
        self.replace_steps(steps);
    }

    /// Uses `steps` as the new cell, ignoring them if they are empty.
    fn replace_steps(&mut self, steps: Vec<Step>) {
        if let Ok(cell) = Cell::new(steps) {
            self.set_cell(cell);
        }
    }
}
