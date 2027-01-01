//! One track as the user edits it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use syzygy_audio::Design;
use syzygy_engine::{Articulation, Cell, Limb, Step, StepDuration, Swing, Tempo, Track};

use super::{StripChoice, TUPLET_RANGE};
use crate::files::display_name;
use crate::instrument::{MadeSound, SoundId, TrackInstrument, Voice};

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

/// The chosen sound and a WAV that can replace it on this track.
/// The choice still supplies the playing part and the fallback if the file goes away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundChoice {
    /// Place in the instrument's [sounds](TrackInstrument::sounds), counted from zero.
    pub variant: usize,
    /// The track's own file, if any.
    pub file: Option<PathBuf>,
}

impl SoundChoice {
    /// One of the instrument's sounds.
    #[must_use]
    pub const fn builtin(variant: usize) -> Self {
        Self {
            variant,
            file: None,
        }
    }

    /// A WAV in place of the first sound.
    #[must_use]
    pub fn file(path: PathBuf) -> Self {
        Self {
            variant: 0,
            file: Some(path),
        }
    }

    /// The chosen slot and any track WAV, independent of moves or knob edits.
    #[must_use]
    pub fn source(&self, instrument: &TrackInstrument) -> (SoundId, Option<&Path>) {
        (instrument.sounds().id(self.variant), self.file.as_deref())
    }

    /// The name of the chosen sound or its replacement.
    #[must_use]
    pub fn label(&self, instrument: &TrackInstrument) -> String {
        self.file.as_deref().map_or_else(
            || instrument.sound_label(self.variant).into_owned(),
            display_name,
        )
    }

    /// Keep a loaded file and use the last sound if a choice has gone away.
    pub(super) fn within(mut self, instrument: &TrackInstrument) -> Self {
        self.variant = self.variant.min(instrument.sounds().last());
        self
    }
}

/// One track in the editor: what the engine needs, plus the text being typed.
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
    /// Follow the pattern unless given a choice of its own, including straight.
    pub swing: Option<Swing>,
    /// The sound this track plays.
    pub sound: SoundChoice,
    /// A fixed hand or foot. With no assignment the drummer can use either
    /// hand for a stick stroke and the usual foot for each pedal.
    pub limb: Option<Limb>,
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
            swing,
            sound,
            limb,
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
            && *swing == other.swing
            && *sound == other.sound
            && *limb == other.limb
            && *strip == other.strip
            && *muted == other.muted
            && *solo == other.solo
    }
}

/// Shared by the limb menu and the overview's suggested changes.
pub(super) fn can_use(stroke: Option<Articulation>, limb: Limb) -> bool {
    stroke.is_none_or(|stroke| stroke.info().limb.is_hand() == limb.is_hand())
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
            swing: None,
            sound: SoundChoice::default(),
            limb: None,
            strip: StripChoice::default(),
            muted: false,
            solo: false,
        }
    }

    /// A different set of instrument settings starts on its first sound.
    /// Linking an identical copy keeps the chosen sound. A track's own WAV stays.
    pub fn set_instrument(&mut self, instrument: impl Into<TrackInstrument>) {
        let instrument = instrument.into();
        if self.instrument != instrument {
            self.sound.variant = 0;
        }
        self.revise_instrument(instrument);
    }

    /// Rebind an edited instrument to the same track and its chosen sound.
    pub(super) fn revise_instrument(&mut self, instrument: impl Into<TrackInstrument>) {
        self.instrument = instrument.into();
        let sound = std::mem::take(&mut self.sound);
        self.set_sound(sound);
    }

    /// Keep a chosen hand when moving between stick strokes, but reset it
    /// when the player switches to a pedal (and vice versa).
    pub(super) fn set_sound(&mut self, choice: SoundChoice) {
        self.sound = choice.within(&self.instrument);
        self.limb = self.limb.filter(|&limb| self.can_use(limb));
    }

    /// A sound with no known technique can be played from any pad or pedal.
    #[must_use]
    pub fn can_use(&self, limb: Limb) -> bool {
        can_use(self.selected_sound().articulation, limb)
    }

    /// What this row sounds like.
    #[must_use]
    pub fn voice(&self) -> Voice {
        self.sound.file.as_ref().map_or_else(
            || self.instrument.voice(self.sound.variant),
            |path| Voice::File(path.clone()),
        )
    }

    /// The sound a track has selected, even while a WAV plays in its place.
    #[must_use]
    pub fn selected_sound(&self) -> &MadeSound {
        self.instrument.sounds().get(self.sound.variant)
    }

    /// The chosen design plays while a file cannot be loaded.
    #[must_use]
    pub fn stand_in(&self) -> Design {
        self.selected_sound().design
    }

    /// The name of this row's sound, as shown in its drop-down.
    #[must_use]
    pub fn sound_label(&self) -> String {
        self.sound.label(&self.instrument)
    }

    /// Spacing on the track's own clock. Explicit tuplets stay even,
    /// including four over one, which has the same length as sixteenths.
    #[must_use]
    pub fn timing(&self, pattern: Swing) -> StepDuration {
        self.step.duration().swung(self.swing.unwrap_or(pattern))
    }

    /// The nominal step width for editing, in master beats.
    ///
    /// A track that follows the master tempo uses its plain step duration. A
    /// track with its own tempo gets that duration converted to master beats.
    /// If the conversion overflows, this falls back to the plain duration, so
    /// the music never breaks.
    #[must_use]
    pub fn effective_step(&self, master: Tempo) -> StepDuration {
        self.in_master_beats(self.step.duration(), master)
    }

    fn in_master_beats(&self, plain: StepDuration, master: Tempo) -> StepDuration {
        self.own_bpm
            .and_then(|own| plain.at_tempo(own, master))
            .unwrap_or(plain)
    }

    /// The engine track this row stands for, under the master tempo `master`.
    #[must_use]
    pub fn to_track(&self, master: Tempo, swing: Swing) -> Track {
        Track {
            part: self.instrument.part(self.sound.variant),
            cell: self.cell.clone(),
            step: self.in_master_beats(self.timing(swing).resolved(), master),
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
