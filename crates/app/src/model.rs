//! The editable state of the app: pure logic, no drawing and no audio.
//!
//! The UI shows a [`Model`] and asks it to change. Everything here is plain
//! data, so it can be tested without opening a window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::files::display_name;
use syzygy_audio::{EqSettings, MAX_TRACKS, StripSettings, VARIANTS, variant_name};
use syzygy_engine::{
    Beats, Cell, Instrument, Overview, OverviewError, Pattern, Step, StepDuration, Tempo, Track,
};
use syzygy_export::{LayoutOptions, Sheet, layout};

/// The longest cell a track can have when it is resized with the buttons.
pub const MAX_CELL_LEN: usize = 32;
/// The notation a freshly added track starts with.
const NEW_TRACK_NOTATION: &str = "X...";
/// The tempo the app starts at.
const DEFAULT_TEMPO: Tempo = Tempo::clamped(100);
/// The range of a tuplet's two numbers.
pub const TUPLET_RANGE: std::ops::RangeInclusive<u64> = 1..=32;
/// The range of a tempo in beats per minute: the engine's.
pub const BPM_RANGE: std::ops::RangeInclusive<u16> = Tempo::MIN_BPM..=Tempo::MAX_BPM;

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
/// instrument's third sound and a loaded file stays loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoundChoice {
    /// One of the instrument's synthesised sounds, counted from 0 (below `VARIANTS`).
    Builtin(usize),
    /// A WAV file the user picked.
    Custom(PathBuf),
}

impl Default for SoundChoice {
    /// The instrument's original built-in sound.
    fn default() -> Self {
        Self::Builtin(0)
    }
}

impl SoundChoice {
    /// The text shown for this choice: a built-in's name such as "Deep", or a file's name.
    #[must_use]
    pub fn label(&self, instrument: Instrument) -> String {
        match self {
            Self::Builtin(variant) => variant_name(instrument, *variant).to_owned(),
            Self::Custom(path) => display_name(path),
        }
    }
}

/// One limb in the editor: what the engine needs, plus the text being typed.
#[derive(Debug, Clone)]
pub struct TrackRow {
    /// Who this row is, whatever its place in the list. Not part of equality.
    pub id: RowId,
    /// The instrument this row plays.
    pub instrument: Instrument,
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
        self.instrument == other.instrument
            && self.cell == other.cell
            && self.step == other.step
            && self.notation == other.notation
            && self.notation_error == other.notation_error
            && self.own_bpm == other.own_bpm
            && self.sound == other.sound
            && self.strip == other.strip
            && self.muted == other.muted
            && self.solo == other.solo
    }
}

impl Eq for TrackRow {}

impl TrackRow {
    /// Builds a row from notation text such as `X..x`, or `None` if it is invalid.
    #[must_use]
    pub fn from_notation(instrument: Instrument, notation: &str, step: StepChoice) -> Option<Self> {
        let cell: Cell = notation.parse().ok()?;
        Some(Self {
            id: RowId::next(),
            instrument,
            notation: cell.to_string(),
            cell,
            step,
            notation_error: None,
            own_bpm: None,
            sound: SoundChoice::default(),
            strip: StripChoice::default(),
            muted: false,
            solo: false,
        })
    }

    /// The name of this row's sound, as shown in its drop-down.
    #[must_use]
    pub fn sound_label(&self) -> String {
        self.sound.label(self.instrument)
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
            instrument: self.instrument,
            cell: self.cell.clone(),
            step: self.effective_step(master),
        }
    }

    /// Replaces the cell and rewrites the notation text to match.
    fn set_cell(&mut self, cell: Cell) {
        self.notation = cell.to_string();
        self.notation_error = None;
        self.cell = cell;
    }

    /// Changes the steps with `edit`, ignoring the result if it would be empty.
    fn edit_steps(&mut self, edit: impl FnOnce(&mut Vec<Step>)) {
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

/// The equalizer as the user sets it: whole decibels per band, `-12..=12`.
///
/// Whole numbers keep comparisons exact and the file format simple. The audio
/// side works in `f32` decibels; [`EqChoice::to_settings`] converts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EqChoice {
    /// Bass boost or cut, in decibels.
    pub low: i8,
    /// Mid boost or cut, in decibels.
    pub mid: i8,
    /// Treble boost or cut, in decibels.
    pub high: i8,
}

impl EqChoice {
    /// The most a band can boost or cut, in whole decibels. Matches the audio crate's limit.
    pub const MAX_DB: i8 = 12;

    /// The allowed range of one band, for sliders and for checking files.
    pub const RANGE: std::ops::RangeInclusive<i8> = -Self::MAX_DB..=Self::MAX_DB;

    /// A choice with every band clamped into [`EqChoice::RANGE`].
    #[must_use]
    pub fn new(low: i8, mid: i8, high: i8) -> Self {
        let clamp = |db: i8| db.clamp(*Self::RANGE.start(), *Self::RANGE.end());
        Self {
            low: clamp(low),
            mid: clamp(mid),
            high: clamp(high),
        }
    }

    /// Whether every band is 0 dB, so the sound is not changed.
    #[must_use]
    pub const fn is_flat(self) -> bool {
        self.low == 0 && self.mid == 0 && self.high == 0
    }

    /// The settings the audio side understands.
    #[must_use]
    pub fn to_settings(self) -> EqSettings {
        EqSettings::new(
            f32::from(self.low),
            f32::from(self.mid),
            f32::from(self.high),
        )
    }
}

/// One channel strip as the user sets it: a volume and an equalizer.
///
/// Every track has one and so does the master output. The volume is a whole
/// number from 0 to 100 on a slider; [`StripChoice::to_settings`] turns it
/// into the audio side's linear gain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripChoice {
    /// The volume in percent of the slider, `0..=100`.
    pub volume: u8,
    /// The three-band equalizer.
    pub eq: EqChoice,
}

impl StripChoice {
    /// The slider's full volume, which leaves the level as it is.
    pub const MAX_VOLUME: u8 = 100;

    /// The allowed volumes, for sliders and for checking files.
    pub const VOLUME_RANGE: std::ops::RangeInclusive<u8> = 0..=Self::MAX_VOLUME;

    /// A strip with its volume clamped into [`StripChoice::VOLUME_RANGE`].
    #[must_use]
    pub fn new(volume: u8, eq: EqChoice) -> Self {
        Self {
            volume: volume.min(Self::MAX_VOLUME),
            eq,
        }
    }

    /// Sets the equalizer bands in decibels, each clamped to `-12..=12`.
    pub fn set_eq(&mut self, low: i8, mid: i8, high: i8) {
        self.eq = EqChoice::new(low, mid, high);
    }

    /// Makes the equalizer flat again.
    pub fn reset_eq(&mut self) {
        self.eq = EqChoice::default();
    }

    /// Whether the strip leaves the sound alone: full volume and a flat equalizer.
    #[must_use]
    pub const fn is_neutral(self) -> bool {
        self.volume == Self::MAX_VOLUME && self.eq.is_flat()
    }

    /// The settings the audio side understands.
    ///
    /// The gain is the square of the slider position, so the lower half of the
    /// slider is gentler than a straight line would be. Full volume is
    /// exactly 1, which keeps the sound bit for bit as it was.
    #[must_use]
    pub fn to_settings(self) -> StripSettings {
        let position = f32::from(self.volume.min(Self::MAX_VOLUME)) / f32::from(Self::MAX_VOLUME);
        StripSettings::new(position * position, self.eq.to_settings())
    }
}

impl Default for StripChoice {
    /// Full volume and a flat equalizer.
    fn default() -> Self {
        Self {
            volume: Self::MAX_VOLUME,
            eq: EqChoice::default(),
        }
    }
}

/// Everything the user can edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// The tracks, top to bottom.
    pub rows: Vec<TrackRow>,
    /// The master tempo.
    pub bpm: Tempo,
    /// The master volume and equalizer, applied to the whole mix.
    pub master: StripChoice,
}

impl Default for Model {
    /// The showcase pattern: four limbs of different lengths on 1/16 notes.
    fn default() -> Self {
        let rows = [
            (Instrument::Kick, "X..."),
            (Instrument::Snare, "....X..."),
            (Instrument::HiHat, "X.."),
            (Instrument::RideBell, "X.xx."),
        ]
        .into_iter()
        .filter_map(|(instrument, notation)| {
            TrackRow::from_notation(instrument, notation, StepChoice::Sixteenth)
        })
        .collect();
        Self {
            rows,
            bpm: DEFAULT_TEMPO,
            master: StripChoice::default(),
        }
    }
}

impl Model {
    /// The pattern the engine and the audio player work with.
    ///
    /// Step durations are in master beats, so a track with its own tempo
    /// depends on [`Model::bpm`] too.
    #[must_use]
    pub fn pattern(&self) -> Pattern {
        Pattern {
            tracks: self.rows.iter().map(|row| row.to_track(self.bpm)).collect(),
        }
    }

    /// Whether the track at `index` is heard.
    ///
    /// The usual mixer rule: a muted track is silent, and while any track is
    /// soloed only the soloed ones sound, so a track that is both muted and
    /// soloed is silent. A track that does not exist is not heard.
    #[must_use]
    pub fn is_audible(&self, index: usize) -> bool {
        let any_solo = self.rows.iter().any(|row| row.solo);
        self.rows
            .get(index)
            .is_some_and(|row| !row.muted && (row.solo || !any_solo))
    }

    /// The strip the audio plays the track at `index` with: its own volume and
    /// equalizer, with the gain brought to 0 when the track is not heard.
    ///
    /// Only the gain is changed, so the stored volume is kept, and the audio
    /// side ramps to the new gain instead of cutting. `None` for a track that
    /// does not exist.
    #[must_use]
    pub fn strip_settings(&self, index: usize) -> Option<StripSettings> {
        let row = self.rows.get(index)?;
        let settings = row.strip.to_settings();
        Some(if self.is_audible(index) {
            settings
        } else {
            StripSettings::new(0.0, settings.eq())
        })
    }

    /// The numbers of the tracks (from 0) whose notation text cannot be
    /// understood, so that the track still plays its last valid cell.
    #[must_use]
    pub fn invalid_notation_rows(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.notation_error.is_some())
            .map(|(index, _)| index)
            .collect()
    }

    /// The pattern without the tracks that are not heard, for the MIDI export.
    #[must_use]
    pub fn audible_pattern(&self) -> Pattern {
        Pattern {
            tracks: self
                .rows
                .iter()
                .enumerate()
                .filter(|(index, _)| self.is_audible(*index))
                .map(|(_, row)| row.to_track(self.bpm))
                .collect(),
        }
    }

    /// Appends a track, unless there are already [`MAX_TRACKS`] of them.
    ///
    /// The new track plays the first instrument no row uses yet, or the kick
    /// when all of them are taken.
    pub fn add_row(&mut self) {
        if self.rows.len() >= MAX_TRACKS {
            return;
        }
        let instrument = Instrument::ALL
            .into_iter()
            .find(|candidate| self.rows.iter().all(|row| row.instrument != *candidate))
            .unwrap_or(Instrument::Kick);
        self.rows.extend(TrackRow::from_notation(
            instrument,
            NEW_TRACK_NOTATION,
            StepChoice::Sixteenth,
        ));
    }

    /// Removes a track; does nothing if `index` is out of range.
    pub fn remove_row(&mut self, index: usize) {
        if index < self.rows.len() {
            self.rows.remove(index);
        }
    }

    /// Moves the track at `from` to place `to`; the others keep their order.
    ///
    /// Afterwards the track is at index `to`. Does nothing if either place does
    /// not exist, or if the track would stay where it is.
    pub fn move_row(&mut self, from: usize, to: usize) {
        let count = self.rows.len();
        if from != to && from < count && to < count {
            let row = self.rows.remove(from);
            self.rows.insert(to, row);
        }
    }

    /// Moves a step to the next strength: rest, stroke, accent, ghost, rest...
    pub fn cycle_step(&mut self, row: usize, step_index: usize) {
        self.edit_step(row, step_index, |step| match step {
            Step::Rest => Step::Stroke,
            Step::Stroke => Step::Accent,
            Step::Accent => Step::Ghost,
            Step::Ghost => Step::Rest,
        });
    }

    /// Turns a step back into a rest.
    pub fn clear_step(&mut self, row: usize, step_index: usize) {
        self.edit_step(row, step_index, |_| Step::Rest);
    }

    /// Resizes a cell to `len` steps (1 to [`MAX_CELL_LEN`]), padding with
    /// rests or cutting steps off the end.
    pub fn set_length(&mut self, row: usize, len: usize) {
        let len = len.clamp(1, MAX_CELL_LEN);
        if let Some(row) = self.rows.get_mut(row) {
            row.edit_steps(|steps| steps.resize(len, Step::Rest));
        }
    }

    /// Gives a track its own tempo, or `None` to make it follow the master tempo again.
    pub fn set_own_bpm(&mut self, row: usize, own_bpm: Option<Tempo>) {
        if let Some(row) = self.rows.get_mut(row) {
            row.own_bpm = own_bpm;
        }
    }

    /// Chooses the sound a track plays. A built-in variant past the last one becomes the last.
    pub fn set_sound(&mut self, row: usize, sound: SoundChoice) {
        if let Some(row) = self.rows.get_mut(row) {
            row.sound = match sound {
                SoundChoice::Builtin(variant) => SoundChoice::Builtin(variant.min(VARIANTS - 1)),
                custom @ SoundChoice::Custom(_) => custom,
            };
        }
    }

    /// Applies text typed into the notation field.
    ///
    /// Valid text replaces the cell. Invalid text keeps the old cell, so the
    /// music never breaks while the user is typing, and records the problem.
    pub fn set_notation(&mut self, row: usize, text: &str) {
        let Some(row) = self.rows.get_mut(row) else {
            return;
        };
        // The one place the limit is enforced for typed text: a cell has at
        // most `MAX_CELL_LEN` steps everywhere (the length buttons, the file
        // format), and a longer one could be saved but not opened again.
        if text.chars().nth(MAX_CELL_LEN).is_some() {
            row.notation = text.chars().take(MAX_CELL_LEN).collect();
            row.notation_error = Some(format!("a cell has at most {MAX_CELL_LEN} steps"));
            return;
        }
        match text.parse::<Cell>() {
            Ok(cell) => {
                // The cell's own text equals what was typed.
                row.set_cell(cell);
            }
            Err(error) => {
                text.clone_into(&mut row.notation);
                row.notation_error = Some(error.to_string());
            }
        }
    }

    /// Changes one step of one row, if both exist.
    fn edit_step(&mut self, row: usize, step_index: usize, edit: fn(Step) -> Step) {
        if let Some(row) = self.rows.get_mut(row) {
            row.edit_steps(|steps| {
                if let Some(step) = steps.get_mut(step_index) {
                    *step = edit(*step);
                }
            });
        }
    }
}

/// How the pattern lines up again, in words, for the top bar.
///
/// This describes a pattern that started at beat 0 and was not changed in
/// its timing since. After a tempo change while playing, use
/// [`realignment_after_play_text`].
#[must_use]
pub fn realignment_text(pattern: &Pattern) -> String {
    realignment(pattern, false)
}

/// How the pattern lines up again when it is not lined up now: a tempo changed
/// while playing, so a track with its own tempo no longer sits where it would
/// have from beat 0. The pattern realigns at its usual interval, but only from
/// the next Play, which starts every track from beat 0 again.
#[must_use]
pub fn realignment_after_play_text(pattern: &Pattern) -> String {
    realignment(pattern, true)
}

fn realignment(pattern: &Pattern, after_play: bool) -> String {
    if pattern.tracks.is_empty() {
        return "Add a track to begin".to_owned();
    }
    let Some(cycle) = pattern.cycle() else {
        return "Never realigns in a reasonable time".to_owned();
    };
    let beats = mixed_number(cycle);
    let bars = mixed_number(cycle / Beats::from_integer(4));
    if after_play {
        return format!(
            "Realigns every {beats} {} after the next Play (tempo changed while playing)",
            unit(cycle, "beat"),
        );
    }
    format!(
        "Realigns every {beats} {} ({bars} {} of 4/4)",
        unit(cycle, "beat"),
        unit(cycle / Beats::from_integer(4), "bar"),
    )
}

/// What the Overview panel shows for a pattern, and if it shows nothing, why.
///
/// The overview needs every track to follow one beat, so it is only drawn
/// when no track has its own tempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverviewState {
    /// The pattern, unrolled over one cycle.
    Shown(Overview),
    /// A track has its own tempo, so the tracks do not share one beat.
    OwnTempo,
    /// The cycle holds too many steps, or lasts too many beats, to draw in full.
    TooLong,
    /// There are no tracks.
    Empty,
}

impl OverviewState {
    /// What to show for `model`.
    #[must_use]
    pub fn of(model: &Model) -> Self {
        Self::new(
            &model.pattern(),
            model.rows.iter().any(|row| row.own_bpm.is_some()),
        )
    }

    /// What to show for `pattern`, whose tracks have an own tempo or not.
    #[must_use]
    pub fn new(pattern: &Pattern, has_own_tempo: bool) -> Self {
        if has_own_tempo {
            return Self::OwnTempo;
        }
        match Overview::new(pattern) {
            Ok(overview) => Self::Shown(overview),
            Err(OverviewError::Empty) => Self::Empty,
            Err(OverviewError::TooLong) => Self::TooLong,
        }
    }

    /// The overview, if it is shown.
    #[must_use]
    pub const fn overview(&self) -> Option<&Overview> {
        match self {
            Self::Shown(overview) => Some(overview),
            Self::OwnTempo | Self::TooLong | Self::Empty => None,
        }
    }

    /// Why the overview is not shown, or `None` while it is.
    #[must_use]
    pub const fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Shown(_) => None,
            Self::OwnTempo => {
                Some("a track has its own tempo, so the tracks do not share one beat")
            }
            Self::TooLong => {
                Some("the pattern takes too many steps or beats to realign to draw in full")
            }
            Self::Empty => Some("there are no tracks"),
        }
    }

    /// One sentence for the panel: what the overview holds, or why it is not
    /// shown. It is also what a screen reader reads, since the picture is not.
    #[must_use]
    pub fn summary(&self) -> String {
        match self {
            Self::Shown(overview) => {
                let tracks = overview.lanes().len();
                let meetings = overview.meetings().len();
                let meet = match meetings {
                    0 => "limbs never meet".to_owned(),
                    1 => "limbs meet once".to_owned(),
                    many => format!("limbs meet {many} times"),
                };
                format!(
                    "Overview: {} {}, {tracks} {}, {meet}",
                    mixed_number(overview.cycle()),
                    unit(overview.cycle(), "beat"),
                    if tracks == 1 { "track" } else { "tracks" },
                )
            }
            Self::Empty => "Overview: add a track to see it".to_owned(),
            Self::OwnTempo | Self::TooLong => {
                format!("Overview hidden: {}", self.reason().unwrap_or_default())
            }
        }
    }
}

/// The room for the track names at the left of every line of the overview.
const OVERVIEW_LABEL_WIDTH: f32 = 76.0;

/// The overview laid out on a page `width` units wide, with `header_height`
/// units free above it for a title. Each lane is named by its track number and
/// instrument.
#[must_use]
pub fn overview_sheet(overview: &Overview, width: f32, header_height: f32) -> Sheet {
    let labels = overview
        .lanes()
        .iter()
        .enumerate()
        .map(|(index, lane)| format!("{} {}", index + 1, lane.instrument.name()))
        .collect();
    layout(
        overview,
        &LayoutOptions {
            width,
            label_width: OVERVIEW_LABEL_WIDTH,
            header_height,
            labels,
        },
    )
}

/// The overview for the window, built when the pattern changes and not on every frame.
///
/// It remembers the pattern it was built for, and the sheet it laid out for the
/// last width, so neither is worked out again until something they depend on changes.
#[derive(Debug, Clone)]
pub struct OverviewCache {
    pattern: Pattern,
    own_tempo: bool,
    state: OverviewState,
    /// The width the sheet was laid out for, and the sheet.
    sheet: Option<(f32, Sheet)>,
}

impl OverviewCache {
    /// Builds the overview of `pattern`; see [`OverviewState::new`].
    #[must_use]
    pub fn new(pattern: &Pattern, has_own_tempo: bool) -> Self {
        Self {
            pattern: pattern.clone(),
            own_tempo: has_own_tempo,
            state: OverviewState::new(pattern, has_own_tempo),
            sheet: None,
        }
    }

    /// Builds the overview again if `pattern` or `has_own_tempo` is not what
    /// it was built for. Returns whether it did.
    pub fn refresh(&mut self, pattern: &Pattern, has_own_tempo: bool) -> bool {
        let changed = self.pattern != *pattern || self.own_tempo != has_own_tempo;
        if changed {
            *self = Self::new(pattern, has_own_tempo);
        }
        changed
    }

    /// What the panel shows.
    #[must_use]
    pub const fn state(&self) -> &OverviewState {
        &self.state
    }

    /// The sheet for a panel `width` units wide, if the overview is shown.
    ///
    /// Laid out again only when `width` is a unit or more away from the width
    /// of the sheet kept.
    pub fn sheet(&mut self, width: f32) -> Option<&Sheet> {
        let overview = self.state.overview()?;
        let stale = self
            .sheet
            .as_ref()
            .is_none_or(|(kept, _)| (kept - width).abs() >= 1.0);
        if stale {
            self.sheet = Some((width, overview_sheet(overview, width, 0.0)));
        }
        self.sheet.as_ref().map(|(_, sheet)| sheet)
    }
}

/// `noun`, pluralised unless `amount` is one or less.
#[must_use]
pub fn unit(amount: Beats, noun: &str) -> String {
    if amount <= Beats::from_integer(1) {
        noun.to_owned()
    } else {
        format!("{noun}s")
    }
}

/// Writes a fraction as a mixed number: `4`, `3¾`, `½` or `2 3/7`.
#[must_use]
pub fn mixed_number(value: Beats) -> String {
    let whole = value.to_integer();
    let fraction = value.fract();
    let (numer, denom) = (*fraction.numer(), *fraction.denom());
    if numer == 0 {
        return whole.to_string();
    }
    let glyph = vulgar_fraction(numer, denom);
    let fraction_text = glyph.map_or_else(|| format!("{numer}/{denom}"), String::from);
    match (whole, glyph) {
        (0, _) => fraction_text,
        (_, Some(_)) => format!("{whole}{fraction_text}"),
        (_, None) => format!("{whole} {fraction_text}"),
    }
}

/// The single unicode character for a fraction, if there is one.
const fn vulgar_fraction(numer: u64, denom: u64) -> Option<char> {
    match (numer, denom) {
        (1, 2) => Some('½'),
        (1, 3) => Some('⅓'),
        (2, 3) => Some('⅔'),
        (1, 4) => Some('¼'),
        (3, 4) => Some('¾'),
        (1, 5) => Some('⅕'),
        (2, 5) => Some('⅖'),
        (3, 5) => Some('⅗'),
        (4, 5) => Some('⅘'),
        (1, 6) => Some('⅙'),
        (5, 6) => Some('⅚'),
        (1, 8) => Some('⅛'),
        (3, 8) => Some('⅜'),
        (5, 8) => Some('⅝'),
        (7, 8) => Some('⅞'),
        _ => None,
    }
}

/// A step duration in beats as a float, for display only.
#[must_use]
pub fn step_beats(step: StepDuration) -> f64 {
    let beats = step.beats();
    // Step durations stay small, so these conversions never saturate in practice.
    let numer = u32::try_from(*beats.numer()).unwrap_or(u32::MAX);
    let denom = u32::try_from(*beats.denom()).unwrap_or(1).max(1);
    f64::from(numer) / f64::from(denom)
}

/// Where playback is: the master position and the position of every track on its own clock.
///
/// A track that follows the master tempo is at the master position. A track
/// with its own tempo is at its own position, in its own beats, which the audio
/// side keeps across every change of any tempo. The window reads them as the
/// audio thread publishes them, so a playhead is always where the sound is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Master beats since Play.
    pub beats: f64,
    /// The beats of each track since Play, counted at its own tempo, by track number.
    pub tracks: [f64; MAX_TRACKS],
}

impl Position {
    /// The position when every track is at `beats`.
    #[must_use]
    pub const fn steady(beats: f64) -> Self {
        Self {
            beats,
            tracks: [beats; MAX_TRACKS],
        }
    }

    /// The position of one track; the master position if there is no such track.
    #[must_use]
    pub fn of_track(&self, track: usize) -> f64 {
        self.tracks.get(track).copied().unwrap_or(self.beats)
    }

    /// The position that is being heard when the audio thread has rendered
    /// `self` and the sound takes `latency` to reach the listener.
    ///
    /// Every clock goes back by the same time, which is more or fewer beats
    /// depending on its tempo: `master` for the master clock and the tracks
    /// that follow it, the own tempo for the others. None goes below zero:
    /// before the first sound is heard, nothing moved.
    #[must_use]
    pub fn delayed(self, latency: Duration, master: Tempo, rows: &[TrackRow]) -> Self {
        let delay = latency.as_secs_f64();
        let earlier =
            |beats: f64, tempo: Tempo| (beats - delay * f64::from(tempo.bpm()) / 60.0).max(0.0);
        let mut tracks = self.tracks;
        for (index, beats) in tracks.iter_mut().enumerate() {
            let own = rows.get(index).and_then(|row| row.own_bpm);
            *beats = earlier(*beats, own.unwrap_or(master));
        }
        Self {
            beats: earlier(self.beats, master),
            tracks,
        }
    }
}

/// The slack on top of two audio buffers in [`glide_tolerance`]. It covers the
/// jitter between the clock the window is drawn on and the clock of the audio
/// thread.
pub const GLIDE_SLACK: Duration = Duration::from_millis(10);

/// How long the glide takes to close most of a gap when the published position
/// is ahead of the line. The audio thread has just published it, so it is
/// exactly right and the line is late.
pub const GLIDE_CATCH_UP: Duration = Duration::from_millis(100);

/// How long the glide takes to close most of a gap when the published position
/// is behind the line. That may only be a stale value, up to one buffer old,
/// so the line gives way slowly.
pub const GLIDE_EASE_BACK: Duration = Duration::from_secs(3);

/// How far, in time, the published position may be from the glide's prediction:
/// two audio buffers (the position is published once per buffer, and a frame
/// can land just before or just after a publication) plus [`GLIDE_SLACK`].
#[must_use]
pub fn glide_tolerance(buffer: Duration) -> Duration {
    buffer.saturating_mul(2).saturating_add(GLIDE_SLACK)
}

/// What the glide remembers of its last call.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GlideAnchor {
    /// When the last call was made.
    moment: Instant,
    /// The beats that the last call returned.
    value: f64,
    /// The published beats that the last call saw.
    published: f64,
}

impl GlideAnchor {
    /// The beats for `published` at `now`, `beats_per_second` fast, with `allowed` beats of leeway.
    fn next(&self, published: f64, now: Instant, beats_per_second: f64, allowed: f64) -> f64 {
        // Nothing has been heard yet, as just after Play while the sound is on
        // its way: the line waits at the start and does not run ahead.
        if published <= 0.0 {
            return published;
        }
        let elapsed = now.saturating_duration_since(self.moment);
        let predicted = self.value + elapsed.as_secs_f64() * beats_per_second;
        let error = published - predicted;
        // A position that went backwards, or is not a number, starts over.
        // Written so that a value that is not a number never counts as on.
        let moving_on = published >= self.published;
        if !moving_on || error > allowed {
            published
        } else if error < -allowed {
            published + allowed
        } else {
            let time_constant = if error > 0.0 {
                GLIDE_CATCH_UP
            } else {
                GLIDE_EASE_BACK
            };
            let share = 1.0 - (-elapsed.as_secs_f64() / time_constant.as_secs_f64()).exp();
            predicted + error * share
        }
    }
}

/// A smooth version of the published master position, for the overview's playhead.
///
/// The audio thread publishes its position once per buffer, so the published
/// value stands still between publications and is never ahead of the true
/// position. The glide runs on the wall clock from the value it returned last.
/// A published value far ahead of it, or one that went backwards, is followed
/// at once. One far behind it holds it at the tolerance ahead of that value. In
/// between, the glide is pulled towards the published value: fast when that is
/// ahead, slowly when it is behind. While the published position is still zero,
/// because the first sound has not been heard yet, the line waits at zero
/// instead of running ahead of it. For drawing only, so floats are fine: the
/// musical time of the engine stays exact.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Glide {
    /// What the last call saw and returned; `None` until there is one.
    anchor: Option<GlideAnchor>,
}

impl Glide {
    /// A glide with no anchor yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { anchor: None }
    }

    /// Forgets the last call, for when nothing is playing.
    pub const fn reset(&mut self) {
        self.anchor = None;
    }

    /// The smooth master position at `now`, given the `published` heard position.
    ///
    /// The prediction is the last returned value plus the time since then at
    /// the `master` tempo. See [`Glide`] for what is done with the difference
    /// to `published`, which is allowed to be `tolerance` either way before it
    /// is followed or held. A published value that is not a number is returned
    /// as it is, and the next good one is followed.
    pub fn follow(
        &mut self,
        published: f64,
        now: Instant,
        master: Tempo,
        tolerance: Duration,
    ) -> f64 {
        let beats_per_second = f64::from(master.bpm()) / 60.0;
        let allowed = tolerance.as_secs_f64() * beats_per_second;
        let value = self.anchor.map_or(published, |anchor| {
            anchor.next(published, now, beats_per_second, allowed)
        });
        self.anchor = Some(GlideAnchor {
            moment: now,
            value,
            published,
        });
        value
    }
}

/// The text for the output latency in the window, or `None` while it is unknown.
#[must_use]
pub fn latency_text(latency: Option<Duration>) -> Option<String> {
    latency.map(|latency| format!("Output latency {:.1} ms", latency.as_secs_f64() * 1000.0))
}

/// The index of the step that is sounding when the row's own clock is at `beats`.
///
/// This is for the playhead on screen, so floats are fine. Anything that is
/// not a sensible position (NaN, negative, infinite) gives step 0.
#[must_use]
pub fn playhead_step(beats: f64, row: &TrackRow) -> usize {
    let length = row.cell.len().get();
    let steps = (beats / step_beats(row.step.duration())).floor();
    if !steps.is_finite() || steps < 0.0 {
        return 0;
    }
    let length_f64 = f64::from(u32::try_from(length).unwrap_or(u32::MAX));
    float_to_index(steps.rem_euclid(length_f64), length)
}

/// How long until the playhead or the beat readout shows something new, in seconds.
///
/// The window only needs to be drawn again when this much time has passed, so
/// the app asks for a repaint then instead of drawing as fast as it can. For
/// display only, so floats are fine. Returns `None` when the position is not a
/// sensible number or there is no track and no readout to wait for.
#[must_use]
pub fn seconds_until_visible_change(
    position: Position,
    rows: &[TrackRow],
    master: Tempo,
) -> Option<f64> {
    let sensible = |value: f64| value.is_finite() && value >= 0.0;
    if !sensible(position.beats) {
        return None;
    }
    let seconds_per_beat = |tempo: Tempo| 60.0 / f64::from(tempo.bpm());
    // The playhead of a row moves on at every multiple of its step length on
    // its own clock; the beat readout, which shows whole beats, at every whole
    // beat of the master.
    let readout = Some(left_until_next_multiple(position.beats, 1.0) * seconds_per_beat(master));
    let playheads = rows.iter().enumerate().filter_map(|(index, row)| {
        let beats = position.of_track(index);
        let step = step_beats(row.step.duration());
        let tempo = row.own_bpm.unwrap_or(master);
        sensible(beats).then(|| left_until_next_multiple(beats, step) * seconds_per_beat(tempo))
    });
    playheads
        .chain(readout)
        .filter(|left| left.is_finite() && *left > 0.0)
        .min_by(f64::total_cmp)
}

/// How far `position` is from the next whole multiple of `length`.
fn left_until_next_multiple(position: f64, length: f64) -> f64 {
    ((position / length).floor() + 1.0).mul_add(length, -position)
}

// The value is already floored, non-negative and below `length`, so neither
// the truncation nor the sign change can lose anything.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn float_to_index(value: f64, length: usize) -> usize {
    (value as usize).min(length.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::error::Error;
    use syzygy_audio::MAX_GAIN_DB;
    use syzygy_engine::Track;

    fn notations(model: &Model) -> Vec<String> {
        model.rows.iter().map(|row| row.notation.clone()).collect()
    }

    fn tempo(bpm: u16) -> Tempo {
        Tempo::clamped(bpm)
    }

    fn millis(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    #[test]
    fn the_glide_tolerance_is_two_buffers_and_the_slack() {
        assert_eq!(glide_tolerance(Duration::ZERO), GLIDE_SLACK);
        assert_eq!(glide_tolerance(millis(5)), millis(20));
        assert_eq!(glide_tolerance(Duration::MAX), Duration::MAX);
    }

    #[test]
    fn the_glide_starts_at_the_published_position() {
        let mut glide = Glide::new();
        let start = Instant::now();
        assert!((glide.follow(3.0, start, tempo(120), millis(20)) - 3.0).abs() < 1e-12);
    }

    #[test]
    fn the_glide_runs_on_the_clock_between_equal_published_values() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(1.0, start, tempo(120), millis(100));
        // 120 bpm is two beats a second; the published value stands still.
        // The line is ahead of it, so it also eases back, by under a tenth
        // of a percent of its distance here, which the bounds leave room for.
        let mut last = 1.0;
        for step in 1..=3_u32 {
            let at = start + millis(10) * step;
            let beats = glide.follow(1.0, at, tempo(120), millis(100));
            let clock = 1.0 + 0.02 * f64::from(step);
            assert!(beats > last, "{beats} after {last}");
            assert!(beats <= clock && clock - beats < 1e-3, "{beats} {clock}");
            last = beats;
        }
    }

    #[test]
    fn the_glide_moves_only_part_of_the_way_to_a_published_value_inside_the_tolerance() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(0.0, start, tempo(120), millis(20));
        // At 0.5 s the prediction is 1.0; 1.01 is 5 ms ahead, inside 20 ms.
        let beats = glide.follow(1.01, start + millis(500), tempo(120), millis(20));
        assert!(beats > 1.0 && beats < 1.01, "{beats}");
        // Half a second is over three catch-up times: nearly all of the way.
        assert!(1.01 - beats < 0.001, "{beats}");
        // A value behind it moves it back, but only slowly: under a quarter
        // of the way in half a second, where catching up went nearly all of it.
        let mut behind = Glide::new();
        behind.follow(0.0, start, tempo(120), millis(20));
        let beats = behind.follow(0.99, start + millis(500), tempo(120), millis(20));
        assert!(beats < 1.0 && 1.0 - beats < 0.25 * 0.01, "{beats}");
    }

    #[test]
    fn the_glide_snaps_when_the_published_value_jumps_forwards() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(0.0, start, tempo(120), millis(20));
        // 0.5 s later the prediction is 1.0; 2.0 is 500 ms ahead.
        let at = start + millis(500);
        assert!((glide.follow(2.0, at, tempo(120), millis(20)) - 2.0).abs() < 1e-12);
        // The anchor moved with it: 0.25 s on, 2.5.
        let beats = glide.follow(2.5, at + millis(250), tempo(120), millis(20));
        assert!((beats - 2.5).abs() < 1e-9, "{beats}");
    }

    #[test]
    fn the_glide_snaps_when_the_published_value_goes_backwards() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(2.0, start, tempo(120), millis(500));
        // Only 0.1 beats behind the line, well inside the tolerance, but it
        // is behind what was published before: a restart, as after Stop and Play.
        let beats = glide.follow(1.9, start + millis(50), tempo(120), millis(500));
        assert!((beats - 1.9).abs() < 1e-12, "{beats}");
    }

    #[test]
    fn the_glide_snaps_to_the_published_value_after_a_reset() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(5.0, start, tempo(120), millis(20));
        glide.reset();
        assert_eq!(glide, Glide::new());
        // Without the reset, 5.0 at 10 ms would have been about 5.02.
        let beats = glide.follow(5.0, start + millis(10), tempo(120), millis(20));
        assert!((beats - 5.0).abs() < 1e-12);
    }

    #[test]
    fn the_glide_never_follows_a_position_that_is_not_a_number() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(1.0, start, tempo(120), millis(20));
        assert!(
            glide
                .follow(f64::NAN, start + millis(5), tempo(120), millis(20))
                .is_nan()
        );
        let beats = glide.follow(2.0, start + millis(10), tempo(120), millis(20));
        assert!((beats - 2.0).abs() < 1e-12);
    }

    #[test]
    fn a_tempo_change_continues_from_where_the_line_was_at_the_new_speed() {
        let mut glide = Glide::new();
        let start = Instant::now();
        let tolerance = millis(50);
        glide.follow(0.0, start, tempo(120), tolerance);
        // Run on at two beats a second, publishing what the line has reached.
        let before = glide.follow(0.99, start + millis(500), tempo(120), tolerance);
        assert!((before - 1.0).abs() < 0.01, "{before}");
        // The tempo drops to 60: one beat a second from here on, and the
        // 500 ms before it are not run again at the new speed.
        let after = glide.follow(1.1, start + millis(600), tempo(60), tolerance);
        assert!(after > before, "{after} after {before}");
        assert!(
            (after - before - 0.1).abs() < 0.01,
            "{after} after {before}"
        );
    }

    #[test]
    fn a_stalled_publication_lets_the_line_run_on_by_the_tolerance_and_then_stand_still() {
        let mut glide = Glide::new();
        let start = Instant::now();
        let tolerance = glide_tolerance(millis(46));
        // 100 bpm; the published value freezes at 4.0.
        let allowed = tolerance.as_secs_f64() * 100.0 / 60.0;
        let published = 4.0;
        glide.follow(published, start, tempo(100), tolerance);
        let mut last = published;
        let mut highest = published;
        // Two seconds at 24 calls a second.
        for call in 1..=48_u32 {
            let at = start + Duration::from_micros(u64::from(call) * 41_667);
            let beats = glide.follow(published, at, tempo(100), tolerance);
            assert!(beats >= last, "went back: {beats} after {last}");
            assert!(beats <= published + allowed + 1e-9, "{beats}");
            last = beats;
            highest = highest.max(beats);
        }
        assert!((last - (published + allowed)).abs() < 1e-9, "{last}");
        assert!((highest - last).abs() < 1e-12);
    }

    #[test]
    fn a_stalled_publication_holds_the_line_at_the_tolerance_even_from_far_ahead() {
        let mut glide = Glide::new();
        let start = Instant::now();
        glide.follow(4.0, start, tempo(100), millis(50));
        // A long gap with the same published value: the prediction is far
        // ahead of it, so the line stands at published plus the tolerance.
        let beats = glide.follow(4.0, start + millis(5_000), tempo(100), millis(50));
        assert!(
            (beats - (4.0 + 0.05 * 100.0 / 60.0)).abs() < 1e-9,
            "{beats}"
        );
    }

    /// The beats the true position has reached `microseconds` after the start, at 100 bpm.
    fn truth(microseconds: u32) -> f64 {
        f64::from(microseconds) * 100.0 / 60.0 / 1e6
    }

    /// What the audio thread has published at that moment: the truth at its
    /// latest publication, one every 46 ms.
    fn published_at(microseconds: u32) -> f64 {
        truth(microseconds / 46_000 * 46_000)
    }

    /// Calls the glide every 41.667 ms from `first` on for `until` microseconds
    /// and gives each call's moment and returned beats.
    fn simulate(glide: &mut Glide, start: Instant, first: u32, until: u32) -> Vec<(u32, f64)> {
        let tolerance = glide_tolerance(millis(46));
        (0..=(until - first) / 41_667)
            .map(|call| first + call * 41_667)
            .map(|moment| {
                let at = start + Duration::from_micros(u64::from(moment));
                (
                    moment,
                    glide.follow(published_at(moment), at, tempo(100), tolerance),
                )
            })
            .collect()
    }

    /// Whether the glide, from this start, is within `limit` of the truth on
    /// every call between 3 and 5 seconds, and never goes back; gives the
    /// largest distance seen.
    fn settles(mut glide: Glide, first: u32, limit: Duration) -> (bool, f64) {
        let calls = simulate(&mut glide, Instant::now(), first, first + 5_000_000);
        let allowed = truth(u32::try_from(limit.as_micros()).unwrap_or(u32::MAX));
        let worst = calls
            .iter()
            .filter(|(moment, _)| *moment >= first + 3_000_000)
            .map(|(moment, beats)| (beats - truth(*moment)).abs())
            .fold(0.0, f64::max);
        let steady = calls
            .iter()
            .zip(calls.iter().skip(1))
            .all(|((_, before), (_, after))| after >= before);
        (steady && worst <= allowed, worst)
    }

    /// A glide as if its last call, at `moment`, had returned `offset` beats from the truth.
    fn glide_off_by(offset: f64, moment: u32, start: Instant) -> Glide {
        Glide {
            anchor: Some(GlideAnchor {
                moment: start + Duration::from_micros(u64::from(moment)),
                value: truth(moment) + offset,
                published: published_at(moment),
            }),
        }
    }

    #[test]
    fn the_glide_settles_on_the_truth_from_a_late_start() {
        // The first call at 45 ms sees the publication of 0 ms: the first value is 45 ms late.
        let (settled, worst) = settles(Glide::new(), 45_000, millis(10));
        assert!(settled, "worst {worst}");
        // Or from a line that is 45 ms late by the time it is being followed.
        let start = Instant::now();
        let late = glide_off_by(-truth(45_000), 100_000, start);
        let (settled, worst) = settles(late, 100_000 + 41_667, millis(10));
        assert!(settled, "worst {worst}");
    }

    #[test]
    fn the_glide_settles_on_the_truth_from_an_early_start() {
        let start = Instant::now();
        let early = glide_off_by(truth(50_000), 100_000, start);
        let (settled, worst) = settles(early, 100_000 + 41_667, millis(10));
        assert!(settled, "worst {worst}");
    }

    /// The beats the listener has heard `microseconds` after Play at 180 bpm
    /// when the sound takes 184 ms to arrive: none until it does.
    fn heard_at_180(microseconds: u32) -> f64 {
        f64::from(microseconds.saturating_sub(184_000)) * 180.0 / 60.0 / 1e6
    }

    #[test]
    fn the_glide_waits_at_zero_until_the_first_sound_is_heard() -> Result<(), Box<dyn Error>> {
        let tolerance = glide_tolerance(millis(46));
        let start = Instant::now();
        let mut glide = Glide::new();
        // The position is published every 46 ms, and the glide is asked for
        // every 41.667 ms, for five seconds.
        let calls: Vec<(u32, f64, f64)> = (0..=120_u32)
            .map(|call| call * 41_667)
            .map(|moment| {
                let published = heard_at_180(moment / 46_000 * 46_000);
                let at = start + Duration::from_micros(u64::from(moment));
                let beats = glide.follow(published, at, tempo(180), tolerance);
                (moment, published, beats)
            })
            .collect();
        let first_heard = calls
            .iter()
            .position(|(_, published, _)| *published > 0.0)
            .ok_or("nothing was ever heard")?;
        // Several calls come before it, and the line has not moved in any of them.
        assert!(first_heard >= 5, "{first_heard}");
        for (moment, _, beats) in calls.iter().take(first_heard) {
            assert!(beats.abs() < 1e-12, "{beats} at {moment}");
        }
        // After that it follows the sound: it never goes back, and it has
        // settled to within 10 ms (0.03 beats) of what is heard by 3 s.
        assert!(
            calls
                .iter()
                .zip(calls.iter().skip(1))
                .all(|((_, _, before), (_, _, after))| after >= before)
        );
        for (moment, _, beats) in calls.iter().filter(|(moment, ..)| *moment >= 3_000_000) {
            let off = (beats - heard_at_180(*moment)).abs();
            assert!(off <= 0.03, "{off} off at {moment}");
        }
        Ok(())
    }

    fn row(model: &Model, index: usize) -> Result<&TrackRow, &'static str> {
        model.rows.get(index).ok_or("row missing")
    }

    #[test]
    fn a_delayed_position_is_the_rendered_one_minus_the_latency() {
        let rows = Model::default().rows;
        let rendered = Position::steady(2.0);
        // 500 ms at 120 bpm is one beat.
        let heard = rendered.delayed(Duration::from_millis(500), tempo(120), &rows);
        assert_eq!(heard, Position::steady(1.0));
        assert_eq!(
            rendered.delayed(Duration::ZERO, tempo(120), &rows),
            rendered
        );
        // Saturates at the start.
        let start = rendered.delayed(Duration::from_secs(10), tempo(120), &rows);
        assert_eq!(start, Position::steady(0.0));
    }

    #[test]
    fn a_track_with_its_own_tempo_is_delayed_by_beats_of_its_own() {
        let mut model = Model::default();
        model.set_own_bpm(0, Some(tempo(60)));
        let heard =
            Position::steady(2.0).delayed(Duration::from_millis(500), tempo(120), &model.rows);
        // The master and the others go back a beat; the track at 60 bpm half a beat.
        assert!((heard.beats - 1.0).abs() < 1e-9);
        assert!((heard.of_track(0) - 1.5).abs() < 1e-9);
        assert!((heard.of_track(1) - 1.0).abs() < 1e-9);
        // A track that does not exist is at the master position.
        assert!((heard.of_track(MAX_TRACKS) - heard.beats).abs() < 1e-12);
    }

    #[test]
    fn the_playhead_and_the_wake_up_follow_the_delayed_position() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        let kick = row(&model, 0)?;
        // 100 bpm, sixteenths of 0.25 beat = 150 ms. Rendered 0.30 s in
        // (step 2); with 100 ms latency the listener hears 0.20 s (step 1).
        let rendered = Position::steady(0.5);
        assert_eq!(playhead_step(rendered.of_track(0), kick), 2);
        let heard = rendered.delayed(Duration::from_millis(100), tempo(100), &model.rows);
        assert_eq!(playhead_step(heard.of_track(0), kick), 1);
        // The next change is 100 ms away for the delayed position (0.20 s -> 0.30 s),
        // and the same step edge arrives 100 ms later than for the rendered one.
        let wait =
            seconds_until_visible_change(heard, &model.rows, tempo(100)).ok_or("no wake-up")?;
        assert!((wait - 0.1).abs() < 1e-9, "{wait}");
        Ok(())
    }

    #[test]
    fn the_latency_reads_in_milliseconds_and_is_hidden_while_unknown() {
        assert_eq!(latency_text(None), None);
        assert_eq!(
            latency_text(Some(Duration::from_micros(5_330))).as_deref(),
            Some("Output latency 5.3 ms")
        );
        assert_eq!(
            latency_text(Some(Duration::ZERO)).as_deref(),
            Some("Output latency 0.0 ms")
        );
    }

    #[test]
    fn default_is_the_showcase_pattern() {
        let model = Model::default();
        assert_eq!(model.bpm, tempo(100));
        assert_eq!(notations(&model), ["X...", "....X...", "X..", "X.xx."]);
        assert!(model.rows.iter().all(|r| r.step == StepChoice::Sixteenth));
        assert!(model.rows.iter().all(|r| r.notation_error.is_none()));
        assert!(model.rows.iter().all(|r| r.own_bpm.is_none()));
    }

    #[test]
    fn default_pattern_realigns_every_thirty_beats() {
        // lcm(4, 8, 3, 5) = 120 sixteenths = 30 beats.
        let pattern = Model::default().pattern();
        assert_eq!(pattern.cycle(), Some(Beats::from_integer(30)));
        assert_eq!(
            realignment_text(&pattern),
            "Realigns every 30 beats (7½ bars of 4/4)"
        );
    }

    #[test]
    fn rows_start_with_the_first_builtin_sound() {
        let model = Model::default();
        assert!(
            model
                .rows
                .iter()
                .all(|row| row.sound == SoundChoice::Builtin(0))
        );
        let labels: Vec<_> = model
            .rows
            .iter()
            .take(2)
            .map(TrackRow::sound_label)
            .collect();
        assert_eq!(labels, ["Deep", "Crack"]);
    }

    #[test]
    fn set_sound_changes_one_row() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_sound(1, SoundChoice::Builtin(2));
        assert_eq!(row(&model, 1)?.sound, SoundChoice::Builtin(2));
        assert_eq!(row(&model, 1)?.sound_label(), "Rim");
        assert_eq!(row(&model, 0)?.sound, SoundChoice::Builtin(0));
        // Too big a variant is the last one; a missing row is ignored.
        model.set_sound(1, SoundChoice::Builtin(99));
        assert_eq!(row(&model, 1)?.sound, SoundChoice::Builtin(VARIANTS - 1));
        let before = model.clone();
        model.set_sound(99, SoundChoice::Builtin(1));
        assert_eq!(model, before);
        Ok(())
    }

    #[test]
    fn a_custom_sound_is_labelled_with_its_file_name() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_sound(
            0,
            SoundChoice::Custom(PathBuf::from("/samples/big kick.wav")),
        );
        assert_eq!(row(&model, 0)?.sound_label(), "big kick.wav");
        // A path without a file name falls back to the whole path.
        assert_eq!(
            SoundChoice::Custom(PathBuf::from("/")).label(Instrument::Kick),
            "/"
        );
        Ok(())
    }

    #[test]
    fn changing_the_instrument_keeps_the_sound() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_sound(0, SoundChoice::Builtin(1));
        model.set_sound(1, SoundChoice::Custom(PathBuf::from("/a/snare.wav")));
        for row in &mut model.rows {
            row.instrument = Instrument::Ride;
        }
        assert_eq!(row(&model, 0)?.sound, SoundChoice::Builtin(1));
        assert_eq!(row(&model, 0)?.sound_label(), "Dark");
        assert_eq!(row(&model, 1)?.sound_label(), "snare.wav");
        Ok(())
    }

    #[test]
    fn step_choice_labels_and_durations() {
        assert_eq!(StepChoice::Quarter.label(), "1/4");
        assert_eq!(StepChoice::Eighth.label(), "1/8");
        assert_eq!(StepChoice::EighthTriplet.label(), "1/8 triplet");
        assert_eq!(StepChoice::Sixteenth.label(), "1/16");
        assert_eq!(StepChoice::DEFAULT_TUPLET.label(), "5 over 4");
        assert_eq!(StepChoice::Sixteenth.duration(), StepDuration::SIXTEENTH);
        assert_eq!(
            StepChoice::DEFAULT_TUPLET.duration().beats(),
            Beats::new(4, 5)
        );
    }

    #[test]
    fn common_fractions_have_their_own_character() {
        let expected = [
            ((1, 2), "½"),
            ((1, 3), "⅓"),
            ((2, 3), "⅔"),
            ((1, 4), "¼"),
            ((3, 4), "¾"),
            ((1, 5), "⅕"),
            ((2, 5), "⅖"),
            ((3, 5), "⅗"),
            ((4, 5), "⅘"),
            ((1, 6), "⅙"),
            ((5, 6), "⅚"),
            ((1, 8), "⅛"),
            ((3, 8), "⅜"),
            ((5, 8), "⅝"),
            ((7, 8), "⅞"),
        ];
        for ((numer, denom), text) in expected {
            assert_eq!(mixed_number(Beats::new(numer, denom)), text);
            // With a whole part the character follows it directly.
            assert_eq!(
                mixed_number(Beats::new(numer + 2 * denom, denom)),
                format!("2{text}")
            );
        }
        // Anything else is written out.
        assert_eq!(mixed_number(Beats::new(2, 7)), "2/7");
        assert_eq!(mixed_number(Beats::new(23, 7)), "3 2/7");
    }

    #[test]
    fn every_preset_has_its_label_and_duration() {
        let expected = [
            ("1/4", StepDuration::QUARTER),
            ("1/8", StepDuration::EIGHTH),
            ("1/8 triplet", StepDuration::EIGHTH_TRIPLET),
            ("1/16", StepDuration::SIXTEENTH),
        ];
        for (preset, (label, duration)) in StepChoice::PRESETS.into_iter().zip(expected) {
            assert_eq!(preset.label(), label);
            assert_eq!(preset.duration(), duration);
        }
    }

    #[test]
    fn a_pattern_that_never_realigns_says_so() -> Result<(), Box<dyn Error>> {
        let slow = |numer: u64| -> Result<Track, Box<dyn Error>> {
            Ok(Track {
                instrument: Instrument::Kick,
                cell: "X".parse()?,
                step: StepDuration::new(numer, 1)?,
            })
        };
        // Two huge, nearly equal step lengths: their common multiple overflows.
        let pattern = Pattern {
            tracks: vec![slow(u64::MAX)?, slow(u64::MAX - 1)?],
        };
        assert_eq!(
            realignment_text(&pattern),
            "Never realigns in a reasonable time"
        );
        Ok(())
    }

    #[test]
    fn a_cell_never_becomes_empty() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        // Cutting every step is the one edit that would leave nothing: it is ignored.
        let first = model.rows.first_mut().ok_or("no row")?;
        first.edit_steps(Vec::clear);
        assert_eq!(row(&model, 0)?.notation, "X...");
        Ok(())
    }

    #[test]
    fn tuplet_values_are_clamped() {
        let wild = StepChoice::Tuplet {
            strokes: 0,
            beats: 1000,
        };
        // 0 becomes 1 stroke, 1000 becomes 32 beats.
        assert_eq!(wild.duration().beats(), Beats::from_integer(32));
    }

    #[test]
    fn cycle_step_goes_round() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        let mut seen = Vec::new();
        for _ in 0..5 {
            model.cycle_step(0, 1);
            seen.extend(row(&model, 0)?.cell.steps().get(1).copied());
        }
        assert_eq!(
            seen,
            [
                Step::Stroke,
                Step::Accent,
                Step::Ghost,
                Step::Rest,
                Step::Stroke
            ]
        );
        assert_eq!(row(&model, 0)?.notation, "Xx..");
        Ok(())
    }

    #[test]
    fn clear_step_makes_a_rest() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.clear_step(0, 0);
        assert_eq!(row(&model, 0)?.notation, "....");
        Ok(())
    }

    #[test]
    fn edits_out_of_range_do_nothing() {
        let mut model = Model::default();
        let before = model.clone();
        model.cycle_step(0, 99);
        model.cycle_step(99, 0);
        model.clear_step(99, 0);
        model.set_length(99, 4);
        model.set_notation(99, "X");
        model.remove_row(99);
        assert_eq!(model, before);
    }

    #[test]
    fn set_length_pads_truncates_and_clamps() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_length(0, 6);
        assert_eq!(row(&model, 0)?.notation, "X.....");
        model.set_length(0, 2);
        assert_eq!(row(&model, 0)?.notation, "X.");
        model.set_length(0, 0);
        assert_eq!(row(&model, 0)?.notation, "X");
        model.set_length(0, 500);
        assert_eq!(row(&model, 0)?.cell.len().get(), MAX_CELL_LEN);
        Ok(())
    }

    #[test]
    fn set_notation_accepts_valid_text() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_notation(1, "Xg.x");
        let snare = row(&model, 1)?;
        assert_eq!(snare.cell.to_string(), "Xg.x");
        assert_eq!(snare.notation, "Xg.x");
        assert_eq!(snare.notation_error, None);
        Ok(())
    }

    #[test]
    fn set_notation_refuses_a_cell_longer_than_the_limit() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        let before = row(&model, 0)?.cell.clone();
        model.set_notation(0, &"X".repeat(MAX_CELL_LEN + 1));
        let kick = row(&model, 0)?;
        assert_eq!(kick.cell, before);
        assert_eq!(kick.notation.chars().count(), MAX_CELL_LEN);
        assert!(kick.notation_error.is_some());
        // A pasted megabyte must not end up stored either.
        model.set_notation(0, &"X".repeat(1_000_000));
        assert_eq!(row(&model, 0)?.notation.chars().count(), MAX_CELL_LEN);
        // Exactly the limit is fine.
        model.set_notation(0, &"X".repeat(MAX_CELL_LEN));
        assert_eq!(row(&model, 0)?.cell.len().get(), MAX_CELL_LEN);
        assert_eq!(row(&model, 0)?.notation_error, None);
        Ok(())
    }

    #[test]
    fn set_notation_keeps_the_old_cell_on_error() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_notation(0, "X.q");
        let kick = row(&model, 0)?;
        assert_eq!(kick.cell.to_string(), "X...");
        assert_eq!(kick.notation, "X.q");
        assert_eq!(
            kick.notation_error.as_deref(),
            Some("unknown step symbol 'q'")
        );

        model.set_notation(0, "");
        assert_eq!(
            row(&model, 0)?.notation_error.as_deref(),
            Some("a cell must have at least one step")
        );
        assert_eq!(row(&model, 0)?.cell.to_string(), "X...");

        // A later grid edit repairs the draft.
        model.cycle_step(0, 1);
        assert_eq!(row(&model, 0)?.notation, "Xx..");
        assert_eq!(row(&model, 0)?.notation_error, None);
        Ok(())
    }

    #[test]
    fn add_row_picks_unused_instruments_then_stops() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.add_row();
        // Kick, snare, hi-hat and ride bell are taken; the ride is free.
        assert_eq!(row(&model, 4)?.instrument, Instrument::Ride);
        assert_eq!(row(&model, 4)?.notation, "X...");
        assert_eq!(row(&model, 4)?.step, StepChoice::Sixteenth);
        model.add_row();
        assert_eq!(row(&model, 5)?.instrument, Instrument::Kick);
        for _ in 0..MAX_TRACKS {
            model.add_row();
        }
        assert_eq!(model.rows.len(), MAX_TRACKS);
        Ok(())
    }

    #[test]
    fn remove_row_shrinks_the_list() {
        let mut model = Model::default();
        model.remove_row(0);
        assert_eq!(model.rows.len(), 3);
        assert_eq!(
            notations(&model).first().map(String::as_str),
            Some("....X...")
        );
    }

    #[test]
    fn pattern_mirrors_the_rows() {
        let pattern = Model::default().pattern();
        assert_eq!(pattern.tracks.len(), 4);
        assert_eq!(
            pattern.tracks.first().map(|t| t.instrument),
            Some(Instrument::Kick)
        );
    }

    #[test]
    fn after_a_tempo_change_the_realignment_waits_for_the_next_play() {
        let pattern = Model::default().pattern();
        let text = realignment_after_play_text(&pattern);
        assert!(text.starts_with("Realigns every "), "{text}");
        assert!(
            text.ends_with(" beats after the next Play (tempo changed while playing)"),
            "{text}"
        );
        // The cases that are not about alignment read as before.
        assert_eq!(
            realignment_after_play_text(&Pattern::default()),
            realignment_text(&Pattern::default())
        );
    }

    #[test]
    fn the_tracks_with_invalid_notation_are_found() {
        let mut model = Model::default();
        assert_eq!(model.invalid_notation_rows(), Vec::<usize>::new());
        model.set_notation(1, "X.q");
        model.set_notation(3, "");
        assert_eq!(model.invalid_notation_rows(), vec![1, 3]);
        model.set_notation(1, "X...");
        assert_eq!(model.invalid_notation_rows(), vec![3]);
    }

    fn text_for(tracks: &[(&str, StepChoice)]) -> String {
        let rows = tracks
            .iter()
            .filter_map(|(cell, step)| TrackRow::from_notation(Instrument::Kick, cell, *step))
            .collect::<Vec<_>>();
        let model = Model {
            rows,
            bpm: DEFAULT_TEMPO,
            master: StripChoice::default(),
        };
        realignment_text(&model.pattern())
    }

    #[test]
    fn realignment_whole_numbers() {
        // Cells of 4, 3 and 5 sixteenths: lcm = 60 steps = 15 beats.
        assert_eq!(
            text_for(&[
                ("X...", StepChoice::Sixteenth),
                ("X..", StepChoice::Sixteenth),
                ("X.xx.", StepChoice::Sixteenth)
            ]),
            "Realigns every 15 beats (3¾ bars of 4/4)"
        );
        assert_eq!(
            text_for(&[
                ("X", StepChoice::Quarter),
                ("X", StepChoice::DEFAULT_TUPLET)
            ]),
            "Realigns every 4 beats (1 bar of 4/4)"
        );
    }

    #[test]
    fn realignment_fractions() {
        // Cells of 3 and 5 sixteenths: 15 steps = 3¾ beats.
        assert_eq!(
            text_for(&[
                ("X..", StepChoice::Sixteenth),
                ("X.xx.", StepChoice::Sixteenth)
            ]),
            "Realigns every 3¾ beats (15/16 bar of 4/4)"
        );
        assert_eq!(
            text_for(&[("X.xx.", StepChoice::Sixteenth)]),
            "Realigns every 1¼ beats (5/16 bar of 4/4)"
        );
        assert_eq!(
            text_for(&[("X", StepChoice::Eighth)]),
            "Realigns every ½ beat (⅛ bar of 4/4)"
        );
        // 7/4 beats is 7/16 bar: no vulgar fraction exists for sixteenths.
        assert_eq!(
            text_for(&[("X......", StepChoice::Sixteenth)]),
            "Realigns every 1¾ beats (7/16 bar of 4/4)"
        );
        // 11 steps of 1/16 is 11/4 beats = 2¾ beats; as bars 11/16.
        assert_eq!(
            text_for(&[("X..........", StepChoice::Sixteenth)]),
            "Realigns every 2¾ beats (11/16 bar of 4/4)"
        );
        // Mixed number with no unicode glyph for its fraction.
        assert_eq!(mixed_number(Beats::new(17, 7)), "2 3/7");
    }

    #[test]
    fn realignment_without_tracks() {
        assert_eq!(
            realignment_text(&Pattern::default()),
            "Add a track to begin"
        );
    }

    #[test]
    fn playhead_follows_the_position() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        let kick = row(&model, 0)?;
        // 1/16 steps: step 0 for the first quarter beat, then 1, 2, 3, then wrap.
        assert_eq!(playhead_step(0.0, kick), 0);
        assert_eq!(playhead_step(0.26, kick), 1);
        assert_eq!(playhead_step(0.99, kick), 3);
        assert_eq!(playhead_step(1.0, kick), 0);
        assert_eq!(playhead_step(1.5, kick), 2);
        Ok(())
    }

    #[test]
    fn effective_step_follows_own_tempo() -> Result<(), Box<dyn Error>> {
        let made = TrackRow::from_notation(Instrument::Kick, "X", StepChoice::Quarter);
        let mut row = made.ok_or("row failed")?;
        assert_eq!(row.effective_step(tempo(100)), StepDuration::QUARTER);
        row.own_bpm = Some(tempo(150));
        // 150 against 100 is faster: a beat lasts 2/3 of a master beat.
        assert_eq!(row.effective_step(tempo(100)), StepDuration::new(2, 3)?);
        Ok(())
    }

    #[test]
    fn free_tempo_changes_the_realignment() {
        let rows = (0..2)
            .filter_map(|_| TrackRow::from_notation(Instrument::Kick, "X", StepChoice::Quarter))
            .collect();
        let mut model = Model {
            rows,
            bpm: tempo(100),
            master: StripChoice::default(),
        };
        assert_eq!(
            realignment_text(&model.pattern()),
            "Realigns every 1 beat (¼ bar of 4/4)"
        );
        model.set_own_bpm(1, Some(tempo(150)));
        // Steps of 1 and 2/3 beats line up again every 2 beats.
        assert_eq!(model.pattern().cycle(), Some(Beats::from_integer(2)));
        assert_eq!(
            realignment_text(&model.pattern()),
            "Realigns every 2 beats (½ bar of 4/4)"
        );
    }

    #[test]
    fn set_own_bpm_sets_and_clears() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_own_bpm(0, Some(tempo(120)));
        assert_eq!(row(&model, 0)?.own_bpm, Some(tempo(120)));
        model.set_own_bpm(0, None);
        assert_eq!(row(&model, 0)?.own_bpm, None);
        let before = model.clone();
        model.set_own_bpm(99, Some(tempo(120)));
        assert_eq!(model, before);
        Ok(())
    }

    #[test]
    fn master_tempo_changes_the_pattern_only_for_free_tracks() {
        let mut model = Model::default();
        let before = model.pattern();
        model.bpm = tempo(140);
        assert_eq!(model.pattern(), before);

        model.set_own_bpm(0, Some(tempo(133)));
        let before = model.pattern();
        model.bpm = tempo(100);
        assert_ne!(model.pattern(), before);
    }

    #[test]
    fn playhead_uses_the_effective_step() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.set_own_bpm(0, Some(tempo(200)));
        let kick = row(&model, 0)?;
        // At 200 against 100 a 1/16 step is 1/8 master beat, but the row's own
        // clock counts its own beats: step 1 starts at 0.25 of them.
        assert_eq!(playhead_step(0.26, kick), 1);
        assert_eq!(playhead_step(0.13, kick), 0);
        Ok(())
    }

    #[test]
    fn the_next_visible_change_of_an_own_tempo_row_is_counted_on_its_own_clock()
    -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.rows.truncate(1);
        model.set_own_bpm(0, Some(tempo(120)));
        // The row is 0.2 of its own beats in. At 120 bpm a sixteenth (0.25
        // beat) lasts 0.125 s, so the next one is 0.05 beats or 0.025 s away,
        // although the master beats (300 bpm) say otherwise.
        let mut position = Position::steady(0.3);
        for beats in position.tracks.iter_mut().take(1) {
            *beats = 0.2;
        }
        assert_seconds(
            seconds_until_visible_change(position, &model.rows, tempo(300)),
            0.025,
        )
    }

    #[test]
    fn playhead_survives_nonsense() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        let ride = row(&model, 3)?;
        for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -3.2, -0.0] {
            assert_eq!(playhead_step(position, ride), 0);
        }
        assert!(playhead_step(1.0e300, ride) < ride.cell.len().get());
        assert!(playhead_step(f64::MAX, ride) < ride.cell.len().get());
        Ok(())
    }

    #[test]
    fn every_strip_starts_neutral() {
        let model = Model::default();
        assert!(model.master.is_neutral());
        assert!(model.master.eq.is_flat());
        assert!(model.master.to_settings().is_neutral());
        assert!(model.rows.iter().all(|row| row.strip.is_neutral()));
        assert!(model.rows.iter().all(|row| row.strip.volume == 100));
    }

    #[test]
    fn eq_values_are_clamped() {
        let mut strip = StripChoice::default();
        strip.set_eq(100, -100, 5);
        assert_eq!(strip.eq, EqChoice::new(12, -12, 5));
        assert_eq!((strip.eq.low, strip.eq.mid, strip.eq.high), (12, -12, 5));
        strip.set_eq(i8::MIN, i8::MAX, 0);
        assert_eq!(strip.eq, EqChoice::new(-12, 12, 0));
    }

    #[test]
    fn the_audio_limit_is_not_tighter_than_the_model_limit() {
        let top = EqChoice::new(i8::MAX, i8::MAX, i8::MAX).to_settings();
        assert_eq!(
            top.low_db().to_bits(),
            f32::from(EqChoice::MAX_DB).to_bits()
        );
        assert!(top.low_db() <= MAX_GAIN_DB);
    }

    #[test]
    fn reset_eq_makes_it_flat() {
        let mut strip = StripChoice::default();
        strip.set_eq(3, -4, 5);
        assert!(!strip.eq.is_flat());
        assert!(!strip.is_neutral());
        strip.reset_eq();
        assert!(strip.eq.is_flat());
        assert_eq!(strip.eq, EqChoice::default());
        assert!(strip.is_neutral());
    }

    #[test]
    fn eq_converts_to_audio_settings() {
        let settings = EqChoice::new(-12, 0, 7).to_settings();
        assert_eq!(settings, EqSettings::new(-12.0, 0.0, 7.0));
        assert!(!settings.is_flat());
        assert!(!EqChoice::new(0, 1, 0).is_flat());
    }

    #[test]
    fn full_volume_is_exactly_one_and_the_rest_is_a_square() {
        assert_eq!(
            StripChoice::default().to_settings().gain().to_bits(),
            1.0_f32.to_bits()
        );
        assert_eq!(
            StripChoice::new(0, EqChoice::default())
                .to_settings()
                .gain()
                .to_bits(),
            0.0_f32.to_bits()
        );
        let half = StripChoice::new(50, EqChoice::default()).to_settings();
        assert_eq!(half.gain().to_bits(), 0.25_f32.to_bits());
        // Past the top is held at the top, in the constructor and in the conversion.
        assert_eq!(StripChoice::new(250, EqChoice::default()).volume, 100);
        let unchecked = StripChoice {
            volume: 250,
            eq: EqChoice::default(),
        };
        assert_eq!(unchecked.to_settings().gain().to_bits(), 1.0_f32.to_bits());
        // The volume rises with the slider, and the equalizer travels along.
        let gains: Vec<f32> = (0..=100)
            .map(|volume| {
                StripChoice::new(volume, EqChoice::default())
                    .to_settings()
                    .gain()
            })
            .collect();
        assert!(gains.is_sorted_by(|a, b| a < b));
        let shaped = StripChoice::new(80, EqChoice::new(1, 2, 3)).to_settings();
        assert_eq!(shaped.eq(), EqSettings::new(1.0, 2.0, 3.0));
    }

    /// The default model with the rows `muted` and `solo` (by index) switched on.
    fn mixed(muted: &[usize], solo: &[usize]) -> Model {
        let mut model = Model::default();
        for (index, row) in model.rows.iter_mut().enumerate() {
            row.muted = muted.contains(&index);
            row.solo = solo.contains(&index);
        }
        model
    }

    /// Which of the four default rows are heard.
    fn heard(model: &Model) -> Vec<bool> {
        (0..4).map(|index| model.is_audible(index)).collect()
    }

    #[test]
    fn every_track_is_heard_unless_something_says_otherwise() {
        assert_eq!(heard(&mixed(&[], &[])), [true; 4]);
        assert_eq!(heard(&mixed(&[1], &[])), [true, false, true, true]);
        assert_eq!(heard(&mixed(&[0, 3], &[])), [false, true, true, false]);
    }

    #[test]
    fn while_a_track_is_soloed_only_soloed_tracks_are_heard() {
        assert_eq!(heard(&mixed(&[], &[2])), [false, false, true, false]);
        assert_eq!(heard(&mixed(&[], &[0, 2])), [true, false, true, false]);
        // A soloed track that is also muted is silent, and the solo still silences the others.
        assert_eq!(heard(&mixed(&[2], &[2])), [false; 4]);
        assert_eq!(heard(&mixed(&[0], &[0, 1])), [false, true, false, false]);
    }

    #[test]
    fn a_track_that_does_not_exist_is_not_heard_and_has_no_strip() {
        let model = Model::default();
        assert!(!model.is_audible(4));
        assert_eq!(model.strip_settings(4), None);
    }

    #[test]
    fn a_silenced_track_keeps_its_equalizer_and_its_stored_volume() -> Result<(), Box<dyn Error>> {
        let mut model = mixed(&[1], &[]);
        let strip = StripChoice::new(60, EqChoice::new(-4, 2, 5));
        model.rows.get_mut(1).ok_or("row missing")?.strip = strip;
        let silent = model.strip_settings(1).ok_or("no strip")?;
        assert!(silent.gain() < f32::EPSILON);
        assert_eq!(silent.eq(), strip.to_settings().eq());
        assert_eq!(row(&model, 1)?.strip, strip);
        // A heard track plays with exactly its own strip.
        assert_eq!(
            model.strip_settings(0),
            Some(StripChoice::default().to_settings())
        );
        model.rows.get_mut(1).ok_or("row missing")?.muted = false;
        assert_eq!(model.strip_settings(1), Some(strip.to_settings()));
        Ok(())
    }

    #[test]
    fn the_audible_pattern_leaves_out_the_tracks_that_are_not_heard() {
        let model = mixed(&[1], &[]);
        assert_eq!(model.audible_pattern().tracks.len(), 3);
        assert_eq!(model.pattern().tracks.len(), 4);
        assert_eq!(mixed(&[], &[3]).audible_pattern().tracks.len(), 1);
        assert_eq!(mixed(&[0, 1, 2, 3], &[]).audible_pattern().tracks.len(), 0);
        assert_eq!(
            Model::default().audible_pattern(),
            Model::default().pattern()
        );
    }

    #[test]
    fn muting_and_soloing_make_rows_differ() {
        assert_ne!(mixed(&[0], &[]), Model::default());
        assert_ne!(mixed(&[], &[0]), Model::default());
    }

    #[test]
    fn a_neutral_strip_is_full_volume_and_flat() {
        assert!(!StripChoice::new(99, EqChoice::default()).is_neutral());
        assert!(!StripChoice::new(100, EqChoice::new(0, 0, 1)).is_neutral());
    }

    fn assert_seconds(actual: Option<f64>, expected: f64) -> Result<(), Box<dyn Error>> {
        let actual = actual.ok_or("no change expected")?;
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
        Ok(())
    }

    #[test]
    fn the_next_visible_change_is_the_next_sixteenth() -> Result<(), Box<dyn Error>> {
        let model = Model::default();
        // At 100 bpm a sixteenth is 0.25 beats: 0.15 s.
        let next = seconds_until_visible_change(Position::steady(0.0), &model.rows, tempo(100));
        assert_seconds(next, 0.15)?;
        // A tenth of a beat in, 0.15 beats are left: 0.09 s.
        let next = seconds_until_visible_change(Position::steady(0.1), &model.rows, tempo(100));
        assert_seconds(next, 0.09)?;
        Ok(())
    }

    #[test]
    fn the_next_visible_change_can_be_the_next_whole_beat() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.rows.truncate(1);
        let row = model.rows.first_mut().ok_or("no row")?;
        row.step = StepChoice::Tuplet {
            strokes: 1,
            beats: 8,
        };
        // Steps are 8 beats long, so the readout at beat 1 is next: 0.5 beats at 120 bpm.
        let next = seconds_until_visible_change(Position::steady(0.5), &model.rows, tempo(120));
        assert_seconds(next, 0.25)?;
        Ok(())
    }

    #[test]
    fn the_next_visible_change_follows_the_fastest_row() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        let row = model.rows.get_mut(1).ok_or("no second row")?;
        row.step = StepChoice::Tuplet {
            strokes: 32,
            beats: 1,
        };
        // A step of 1/32 beat at 120 bpm is 1/64 s.
        let next = seconds_until_visible_change(Position::steady(0.0), &model.rows, tempo(120));
        assert_seconds(next, 1.0 / 64.0)?;
        Ok(())
    }

    #[test]
    fn the_next_visible_change_waits_for_a_readout_without_tracks() -> Result<(), Box<dyn Error>> {
        // No rows: only the beat readout can change. Half a beat at 60 bpm is half a second.
        assert_seconds(
            seconds_until_visible_change(Position::steady(0.5), &[], tempo(60)),
            0.5,
        )
    }

    #[test]
    fn the_next_visible_change_survives_nonsense() {
        let model = Model::default();
        for position in [f64::NAN, f64::INFINITY, -1.0] {
            assert_eq!(
                seconds_until_visible_change(Position::steady(position), &model.rows, tempo(100)),
                None
            );
        }
    }

    /// Everything a user can do to the model, as data, so random sequences can be run.
    #[derive(Debug, Clone)]
    enum Operation {
        AddRow,
        RemoveRow(usize),
        CycleStep(usize, usize),
        ClearStep(usize, usize),
        SetLength(usize, usize),
        SetOwnBpm(usize, Option<u16>),
        SetSound(usize, usize),
        SetNotation(usize, String),
        SetBpm(u16),
        SetEq(Option<usize>, i8, i8, i8),
        ResetEq(Option<usize>),
        SetVolume(Option<usize>, u8),
        SetStep(usize, u64, u64),
        MoveRow(usize, usize),
    }

    fn operation() -> impl Strategy<Value = Operation> {
        use proptest::prelude::{Just, any, prop_oneof};
        let row = 0_usize..20;
        // `None` is the master strip.
        let strip = proptest::option::of(row.clone());
        prop_oneof![
            Just(Operation::AddRow),
            row.clone().prop_map(Operation::RemoveRow),
            (row.clone(), 0_usize..40).prop_map(|(r, s)| Operation::CycleStep(r, s)),
            (row.clone(), 0_usize..40).prop_map(|(r, s)| Operation::ClearStep(r, s)),
            (row.clone(), 0_usize..100).prop_map(|(r, n)| Operation::SetLength(r, n)),
            (row.clone(), proptest::option::of(any::<u16>()))
                .prop_map(|(r, b)| Operation::SetOwnBpm(r, b)),
            (row.clone(), 0_usize..10).prop_map(|(r, v)| Operation::SetSound(r, v)),
            (
                row.clone(),
                prop_oneof![3 => "[.gxX]{0,45}", 1 => "[.gxXq ]{0,45}"]
            )
                .prop_map(|(r, t)| Operation::SetNotation(r, t)),
            (20_u16..=400).prop_map(Operation::SetBpm),
            (strip.clone(), any::<i8>(), any::<i8>(), any::<i8>())
                .prop_map(|(s, a, b, c)| Operation::SetEq(s, a, b, c)),
            strip.clone().prop_map(Operation::ResetEq),
            (strip, any::<u8>()).prop_map(|(s, v)| Operation::SetVolume(s, v)),
            (row.clone(), 0_u64..40, 0_u64..40).prop_map(|(r, a, b)| Operation::SetStep(r, a, b)),
            (row.clone(), row).prop_map(|(from, to)| Operation::MoveRow(from, to)),
        ]
    }

    /// The master strip for `None`, else that row's strip, if the row exists.
    fn strip_of(model: &mut Model, row: Option<usize>) -> Option<&mut StripChoice> {
        match row {
            None => Some(&mut model.master),
            Some(row) => model.rows.get_mut(row).map(|row| &mut row.strip),
        }
    }

    fn apply(model: &mut Model, operation: &Operation) {
        match operation {
            Operation::AddRow => model.add_row(),
            Operation::RemoveRow(row) => model.remove_row(*row),
            Operation::MoveRow(from, to) => model.move_row(*from, *to),
            Operation::CycleStep(row, step) => model.cycle_step(*row, *step),
            Operation::ClearStep(row, step) => model.clear_step(*row, *step),
            Operation::SetLength(row, length) => model.set_length(*row, *length),
            Operation::SetOwnBpm(row, bpm) => {
                model.set_own_bpm(*row, bpm.map(Tempo::clamped));
            }
            Operation::SetSound(row, variant) => {
                model.set_sound(*row, SoundChoice::Builtin(*variant));
            }
            Operation::SetNotation(row, text) => model.set_notation(*row, text),
            Operation::SetBpm(bpm) => model.bpm = Tempo::clamped(*bpm),
            Operation::SetEq(strip, low, mid, high) => {
                if let Some(strip) = strip_of(model, *strip) {
                    strip.set_eq(*low, *mid, *high);
                }
            }
            Operation::ResetEq(strip) => {
                if let Some(strip) = strip_of(model, *strip) {
                    strip.reset_eq();
                }
            }
            Operation::SetVolume(strip, volume) => {
                if let Some(strip) = strip_of(model, *strip) {
                    *strip = StripChoice::new(*volume, strip.eq);
                }
            }
            Operation::SetStep(row, strokes, beats) => {
                if let Some(row) = model.rows.get_mut(*row) {
                    row.step = StepChoice::Tuplet {
                        strokes: *strokes,
                        beats: *beats,
                    };
                }
            }
        }
    }

    #[test]
    fn the_default_pattern_has_an_overview_with_a_summary() {
        let state = OverviewState::of(&Model::default());
        assert_eq!(
            state.overview().map(Overview::cycle),
            Some(Beats::from_integer(30))
        );
        // It is shown, so there is no reason why it would not be.
        assert_eq!(state.reason(), None);
        assert_eq!(
            state.summary(),
            "Overview: 30 beats, 4 tracks, limbs meet 44 times"
        );
    }

    #[test]
    fn the_summary_counts_meetings_and_tracks_in_the_singular() {
        let mut model = Model::default();
        for _ in 0..3 {
            model.remove_row(0);
        }
        // One track that never meets another: a quarter of a beat.
        model.set_notation(0, "X");
        assert_eq!(
            OverviewState::of(&model).summary(),
            "Overview: ¼ beat, 1 track, limbs never meet"
        );
        model.add_row();
        model.set_notation(0, "X..");
        model.set_notation(1, "X...");
        // 3 and 4 steps meet at the start, and again only when they realign.
        assert_eq!(
            OverviewState::of(&model).summary(),
            "Overview: 3 beats, 2 tracks, limbs meet once"
        );
    }

    #[test]
    fn a_track_with_its_own_tempo_hides_the_overview_and_says_why() {
        let mut model = Model::default();
        model.set_own_bpm(1, Some(tempo(133)));
        let state = OverviewState::of(&model);
        assert_eq!(state, OverviewState::OwnTempo);
        assert_eq!(state.overview(), None);
        assert!(
            state
                .summary()
                .starts_with("Overview hidden: a track has its own tempo")
        );
    }

    #[test]
    fn a_pattern_that_takes_too_many_steps_hides_the_overview_and_says_why() {
        let mut model = Model::default();
        for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
            model.set_length(row, length);
        }
        let state = OverviewState::of(&model);
        assert_eq!(state, OverviewState::TooLong);
        assert!(
            state
                .summary()
                .starts_with("Overview hidden: the pattern takes too many steps or beats")
        );
    }

    #[test]
    fn a_pattern_with_few_very_long_steps_is_too_long_too_and_the_reason_fits_both() {
        // Two tracks of 41 steps in all, but they realign only after 285,696 beats.
        let mut model = Model::default();
        for _ in 0..2 {
            model.remove_row(0);
        }
        for (index, length) in [32, 9].into_iter().enumerate() {
            model.set_length(index, length);
        }
        // "1 over 32" and "1 over 31": one step in the space of 32 or 31 beats.
        for (row, beats) in model.rows.iter_mut().zip([32_u64, 31]) {
            row.step = StepChoice::Tuplet { strokes: 1, beats };
        }
        let state = OverviewState::of(&model);
        assert_eq!(state, OverviewState::TooLong);
        // The reason does not name a count of steps as the cause.
        assert_eq!(
            state.summary(),
            "Overview hidden: the pattern takes too many steps or beats to realign to draw in full"
        );
    }

    #[test]
    fn no_tracks_give_an_empty_overview() {
        let mut model = Model::default();
        while !model.rows.is_empty() {
            model.remove_row(0);
        }
        let state = OverviewState::of(&model);
        assert_eq!(state, OverviewState::Empty);
        assert_eq!(state.summary(), "Overview: add a track to see it");
        // The panel does not show the reason; an export that is refused does.
        assert_eq!(state.reason(), Some("there are no tracks"));
    }

    #[test]
    fn the_overview_is_built_again_only_when_the_pattern_changes() {
        let mut model = Model::default();
        let mut cache = OverviewCache::new(&model.pattern(), false);
        let first = cache.state().clone();
        assert_eq!(first, OverviewState::of(&model));
        // The same pattern: nothing is built.
        assert!(!cache.refresh(&model.pattern(), false));
        // Something that is not in the pattern, like the master volume, changes nothing.
        model.master.volume = 50;
        assert!(!cache.refresh(&model.pattern(), false));
        model.set_notation(0, "X.x.");
        assert!(cache.refresh(&model.pattern(), false));
        assert_ne!(*cache.state(), first);
        assert_eq!(*cache.state(), OverviewState::of(&model));
        // The same pattern, but a track now has an own tempo: that is what hides it.
        assert!(cache.refresh(&model.pattern(), true));
        assert_eq!(*cache.state(), OverviewState::OwnTempo);
    }

    #[test]
    fn the_sheet_is_laid_out_again_only_when_the_width_changes() {
        let mut cache = OverviewCache::new(&Model::default().pattern(), false);
        let first = cache.sheet(900.0).map(std::ptr::from_ref);
        assert!(first.is_some());
        // Less than a unit of difference is the same width.
        assert_eq!(cache.sheet(900.5).map(std::ptr::from_ref), first);
        assert_eq!(cache.sheet(900.5).map(Sheet::width), Some(900.0));
        // A new width is laid out again, with room for what it holds.
        assert_eq!(cache.sheet(500.0).map(Sheet::width), Some(500.0));
        // Nothing is laid out when the overview is not shown.
        let mut hidden = OverviewCache::new(&Model::default().pattern(), true);
        assert!(hidden.sheet(900.0).is_none());
    }

    #[test]
    fn lanes_are_named_by_track_number_and_instrument() -> Result<(), Box<dyn Error>> {
        let state = OverviewState::of(&Model::default());
        let overview = state
            .overview()
            .ok_or("the default pattern has an overview")?;
        let sheet = overview_sheet(overview, 1000.0, 0.0);
        let labels: Vec<String> = sheet
            .shapes()
            .iter()
            .filter_map(|shape| match &shape.role {
                syzygy_export::Role::LaneLabel { text, .. } => Some(text.clone()),
                _ => None,
            })
            .take(4)
            .collect();
        assert_eq!(labels, ["1 Kick", "2 Snare", "3 Hi-hat", "4 Ride bell"]);
        Ok(())
    }

    /// The names of the rows, top to bottom.
    fn row_ids(model: &Model) -> Vec<RowId> {
        model.rows.iter().map(|row| row.id).collect()
    }

    /// A model with `count` rows (at least one), all different.
    fn model_of(count: usize) -> Model {
        let mut model = Model::default();
        while model.rows.len() < count {
            model.add_row();
        }
        model.rows.truncate(count);
        model
    }

    #[test]
    fn move_row_takes_the_first_to_the_last_place() {
        let mut model = Model::default();
        let ids = row_ids(&model);
        model.move_row(0, 3);
        let expected: Vec<RowId> = ids.iter().skip(1).chain(ids.first()).copied().collect();
        assert_eq!(row_ids(&model), expected);
    }

    #[test]
    fn move_row_takes_the_last_to_the_first_place() {
        let mut model = Model::default();
        let ids = row_ids(&model);
        model.move_row(3, 0);
        let expected: Vec<RowId> = ids
            .last()
            .into_iter()
            .chain(&ids)
            .take(4)
            .copied()
            .collect();
        assert_eq!(row_ids(&model), expected);
    }

    #[test]
    fn move_row_swaps_neighbours_in_either_direction() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        let [a, b, c, d]: [RowId; 4] = row_ids(&model).try_into().map_err(|_| "four rows")?;
        model.move_row(1, 2);
        assert_eq!(row_ids(&model), [a, c, b, d]);
        model.move_row(2, 1);
        assert_eq!(row_ids(&model), [a, b, c, d]);
        Ok(())
    }

    #[test]
    fn move_row_keeps_what_the_row_is_and_changes_only_its_place() -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        model.rows.first_mut().ok_or("no row")?.muted = true;
        let before = model.rows.first().ok_or("no row")?.clone();
        model.move_row(0, 2);
        let moved = model.rows.get(2).ok_or("no row")?;
        assert_eq!(moved, &before);
        assert_eq!(moved.id, before.id);
        Ok(())
    }

    #[test]
    fn move_row_to_the_same_place_or_out_of_range_does_nothing() {
        let mut model = Model::default();
        let before = model.clone();
        let ids = row_ids(&model);
        for (from, to) in [(2, 2), (0, 4), (4, 0), (99, 1), (1, 99), (usize::MAX, 0)] {
            model.move_row(from, to);
            assert_eq!(model, before);
            assert_eq!(row_ids(&model), ids);
        }
    }

    #[test]
    fn move_row_with_a_single_row_or_none_does_nothing() {
        let mut single = model_of(1);
        let before = single.clone();
        single.move_row(0, 0);
        single.move_row(0, 1);
        assert_eq!(single, before);
        let mut none = Model::default();
        none.rows.clear();
        none.move_row(0, 0);
        none.move_row(0, 1);
        assert_eq!(none.rows.len(), 0);
    }

    #[test]
    fn a_reorder_changes_the_pattern_and_the_overview_that_is_built_from_it()
    -> Result<(), Box<dyn Error>> {
        let mut model = Model::default();
        let mut cache = OverviewCache::new(&model.pattern(), false);
        let first = cache.state().clone();
        model.move_row(0, 3);
        // The cache is built again, because the pattern is not what it was built for.
        assert!(cache.refresh(&model.pattern(), false));
        assert_eq!(*cache.state(), OverviewState::of(&model));
        // The same tracks in another order are the same cycle, but the lanes follow the rows.
        assert_eq!(
            cache.state().overview().map(Overview::cycle),
            first.overview().map(Overview::cycle)
        );
        let sheet = cache.sheet(1000.0).ok_or("no sheet")?;
        let labels: Vec<&str> = sheet
            .shapes()
            .iter()
            .filter_map(|shape| match &shape.role {
                syzygy_export::Role::LaneLabel { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .take(4)
            .collect();
        assert_eq!(labels, ["1 Snare", "2 Hi-hat", "3 Ride bell", "4 Kick"]);
        Ok(())
    }

    #[test]
    fn two_rows_that_say_the_same_swap_without_the_pattern_noticing() -> Result<(), Box<dyn Error>>
    {
        // Rows are equal when they say the same thing, whatever their names.
        let mut model = model_of(2);
        let [first, second]: [RowId; 2] = row_ids(&model).try_into().map_err(|_| "two rows")?;
        let copy = model.rows.first().ok_or("no row")?.clone();
        let other = model.rows.get_mut(1).ok_or("no row")?;
        *other = TrackRow { id: second, ..copy };
        let pattern = model.pattern();
        model.move_row(0, 1);
        // Nothing the audio plays changed, but the names swapped: the app tells the
        // two apart through the ids (see `Layout`), not through the pattern.
        assert_eq!(model.pattern(), pattern);
        assert_eq!(row_ids(&model), [second, first]);
        Ok(())
    }

    proptest::proptest! {
        /// A move changes nothing but the place of one row.
        #[test]
        fn move_row_moves_exactly_one_row(
            count in 1..=MAX_TRACKS,
            from in 0_usize..(MAX_TRACKS + 3),
            to in 0_usize..(MAX_TRACKS + 3),
        ) {
            use proptest::prop_assert_eq;
            let mut model = model_of(count);
            let before = row_ids(&model);
            model.move_row(from, to);
            let after = row_ids(&model);
            let mut sorted_before = before.iter().map(|id| id.get()).collect::<Vec<_>>();
            let mut sorted_after = after.iter().map(|id| id.get()).collect::<Vec<_>>();
            sorted_before.sort_unstable();
            sorted_after.sort_unstable();
            prop_assert_eq!(sorted_before, sorted_after);
            if from < count && to < count {
                prop_assert_eq!(after.get(to), before.get(from));
                let others_before: Vec<_> =
                    before.iter().enumerate().filter(|(i, _)| *i != from).map(|(_, id)| id).collect();
                let others_after: Vec<_> =
                    after.iter().enumerate().filter(|(i, _)| *i != to).map(|(_, id)| id).collect();
                prop_assert_eq!(others_before, others_after);
            } else {
                prop_assert_eq!(before, after);
            }
        }
    }

    proptest::proptest! {
        /// Whatever the user does, the model stays valid and everything derived from it works.
        #[test]
        fn random_edits_keep_the_model_valid(
            operations in proptest::collection::vec(operation(), 0..60),
            beats in proptest::prelude::any::<f64>(),
        ) {
            use proptest::prop_assert;
            let mut model = Model::default();
            for operation in &operations {
                apply(&mut model, operation);
                prop_assert!(model.rows.len() <= MAX_TRACKS);
                let strips = model.rows.iter().map(|row| row.strip).chain([model.master]);
                for strip in strips {
                    prop_assert!(StripChoice::VOLUME_RANGE.contains(&strip.volume));
                    prop_assert!(EqChoice::RANGE.contains(&strip.eq.low));
                    prop_assert!(EqChoice::RANGE.contains(&strip.eq.mid));
                    prop_assert!(EqChoice::RANGE.contains(&strip.eq.high));
                }
                for row in &model.rows {
                    prop_assert!((1..=MAX_CELL_LEN).contains(&row.cell.len().get()));
                    if row.notation_error.is_none() {
                        prop_assert_eq!(row.notation.clone(), row.cell.to_string());
                    }
                    prop_assert!(row.notation.chars().count() <= MAX_CELL_LEN);
                                        if let SoundChoice::Builtin(variant) = row.sound {
                        prop_assert!(variant < VARIANTS);
                    }
                    let step = row.effective_step(model.bpm);
                    prop_assert!(step.beats() > Beats::from_integer(0));
                    prop_assert!(playhead_step(beats, row) < row.cell.len().get());
                }
                let pattern = model.pattern();
                prop_assert_eq!(pattern.tracks.len(), model.rows.len());
                // These must not panic, whatever the tuplets and tempos are.
                let _ = realignment_text(&pattern);
                let _ = seconds_until_visible_change(
                    Position::steady(beats),
                    &model.rows,
                    model.bpm,
                );
            }
        }
    }
}
