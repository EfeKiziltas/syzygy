//! The editable state of the app: pure logic, no drawing and no audio.
//!
//! The UI shows a [`Model`] and asks it to change. Everything here is plain
//! data, so it can be tested without opening a window.

mod overview;
mod position;
mod row;
mod strip;
mod wording;

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

use syzygy_audio::{MAX_TRACKS, Start, StripSettings};
use syzygy_engine::{Cell, Instrument, Pattern, PercussionKey, Step, Tempo};

use crate::instrument::{MadeInstrument, MadeSound, Name, SoundList, Tint, TrackInstrument};

pub use overview::{OverviewCache, OverviewState, overview_sheet};
pub use position::{Position, playhead_step, seconds_until_visible_change, step_beats};
pub use row::{RowId, SoundChoice, StepChoice, TrackRow};
pub use strip::{EqChoice, StripChoice};
pub use wording::{
    latency_text, mixed_number, realignment_after_play_text, realignment_text, unit,
};

/// The longest cell a track can have when it is resized with the buttons.
pub const MAX_CELL_LEN: usize = 32;
/// The most characters of typed notation that are kept.
///
/// A cell that is too long is kept as typed, so it can be corrected. It must
/// still have an end: every undo step keeps a copy of the pattern, so one huge
/// paste would be held many times over.
pub const MAX_DRAFT_LEN: usize = 256;
/// The notation a freshly added track starts with.
const NEW_TRACK_NOTATION: &str = "X...";
/// The tempo the app starts at.
const DEFAULT_TEMPO: Tempo = Tempo::clamped(100);
/// The range of a tuplet's two numbers.
pub const TUPLET_RANGE: std::ops::RangeInclusive<u64> = 1..=32;
/// The range of a tempo in beats per minute: the engine's.
pub const BPM_RANGE: std::ops::RangeInclusive<u16> = Tempo::MIN_BPM..=Tempo::MAX_BPM;

/// Everything the user can edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    /// The tracks, top to bottom.
    pub rows: Vec<TrackRow>,
    /// The master tempo.
    pub bpm: Tempo,
    /// The master volume and equalizer, applied to the whole mix.
    pub master: StripChoice,
}

impl Default for Model {
    /// The groove a first launch shows: four limbs of different lengths on
    /// 1/16 notes, in the order of drum notation, with the cymbals at the top
    /// and the kick at the bottom. The ride is a little quieter than the rest.
    fn default() -> Self {
        let rows = [
            (Instrument::Ride, "X.x.x..", 0, 80),
            (Instrument::HiHat, "X...", 2, StripChoice::MAX_VOLUME),
            (Instrument::Snare, "....X...", 0, StripChoice::MAX_VOLUME),
            (Instrument::Kick, "X..", 0, StripChoice::MAX_VOLUME),
        ]
        .into_iter()
        .filter_map(|(instrument, notation, sound, volume)| {
            let mut row = TrackRow::from_notation(instrument, notation, StepChoice::Sixteenth)?;
            row.sound = SoundChoice::Builtin(sound);
            row.strip = StripChoice::new(volume, EqChoice::default());
            Some(row)
        })
        .collect();
        Self {
            rows,
            bpm: DEFAULT_TEMPO,
            master: StripChoice::default(),
        }
    }
}

/// What an instrument is called that somebody makes from the one called `name`.
fn my(name: &str) -> String {
    format!("My {name}")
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

    /// Whether any track has its own tempo, even if it matches the master BPM.
    #[must_use]
    pub fn has_own_tempo(&self) -> bool {
        self.rows.iter().any(|row| row.own_bpm.is_some())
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

    /// The strip of every track, in track order: see [`strip_settings`](Self::strip_settings).
    #[must_use]
    pub fn strips(&self) -> Vec<StripSettings> {
        (0..self.rows.len())
            .filter_map(|index| self.strip_settings(index))
            .collect()
    }

    /// The model as it plays and as a file holds it: a row whose notation text is
    /// invalid shows the last valid cell instead. Rows keep their ids. It is only
    /// a copy when there is such a row.
    #[must_use]
    pub fn playable(&self) -> Cow<'_, Model> {
        let mut playable = Cow::Borrowed(self);
        if self.rows.iter().any(|row| row.notation_error.is_some()) {
            for row in &mut playable.to_mut().rows {
                if row.notation_error.is_some() {
                    row.set_cell(row.cell.clone());
                }
            }
        }
        playable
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
    /// when all of them are taken. Returns the place of the new track.
    pub fn add_row(&mut self) -> Option<usize> {
        let place = self.rows.len();
        if place >= MAX_TRACKS {
            return None;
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
        Some(place)
    }

    /// Appends a track that plays a new instrument made from `start`, with one
    /// sound. It is named and coloured as that of
    /// [`make_instrument`](Self::make_instrument) is. Returns the place of the
    /// track, or `None` when there is no room.
    pub fn add_made(&mut self, start: Start, taken: &dyn Fn(&str) -> bool) -> Option<usize> {
        let place = self.add_row()?;
        let sound = MadeSound {
            name: Name::free("Main", |_| false),
            design: start.design(),
            file: None,
        };
        let like = my(start.name());
        let made = self.newcomer(&like, start.key(), SoundList::from(sound), taken);
        // It is there: it was just added. (Not an `if let`: its else would be a
        // line that no test can reach.)
        let added = self.rows.get_mut(place).into_iter();
        added.for_each(|row| row.set_instrument(Arc::clone(&made)));
        Some(place)
    }

    /// The instruments that somebody made and that a track plays, each once, from
    /// the top.
    #[must_use]
    pub fn made_instruments(&self) -> Vec<Arc<MadeInstrument>> {
        let mut found: Vec<Arc<MadeInstrument>> = Vec::new();
        for made in self.rows.iter().filter_map(|row| row.instrument.made()) {
            if !found.contains(made) {
                found.push(Arc::clone(made));
            }
        }
        found
    }

    /// Has tracks whose made instruments are equal share one, as when a pattern was
    /// read from a file: that is how the tracks that play the same one are known.
    pub(crate) fn share_instruments(&mut self) {
        let known = self.made_instruments();
        for row in &mut self.rows {
            let same = row
                .instrument
                .made()
                .and_then(|made| known.iter().find(|one| *one == made));
            if let Some(same) = same {
                row.instrument = Arc::clone(same).into();
            }
        }
    }

    /// Gives a track an instrument of its own to change, which starts out with the
    /// sound that it played.
    ///
    /// It has a name that no instrument of the pattern has and that `taken` says
    /// no to, and a colour that is not used yet, while there is one.
    pub fn make_instrument(&mut self, row: usize, taken: &dyn Fn(&str) -> bool) {
        let Some(current) = self.rows.get(row) else {
            return;
        };
        let like = match &current.instrument {
            TrackInstrument::Kit(kit) => my(kit.name()),
            TrackInstrument::Made(made) => made.name.to_string(),
        };
        let (key, sounds, chosen) = match &current.instrument {
            TrackInstrument::Kit(kit) => {
                let sounds = current.instrument.sounds();
                let sound = match &current.sound {
                    SoundChoice::Builtin(variant) => sounds.get(*variant).clone(),
                    SoundChoice::Custom(path) => {
                        MadeSound::of_file(path.clone(), sounds.get(0).design, |_| false)
                    }
                };
                (kit.key(), SoundList::from(sound), SoundChoice::default())
            }
            TrackInstrument::Made(made) => {
                let mut sounds = made.sounds.clone();
                let chosen = match &current.sound {
                    // With no room for it, the track goes on playing the file.
                    SoundChoice::Custom(path) => sounds
                        .add_file(path.clone())
                        .map_or_else(|| current.sound.clone(), SoundChoice::Builtin),
                    own @ SoundChoice::Builtin(_) => own.clone(),
                };
                (made.key, sounds, chosen)
            }
        };
        let made = self.newcomer(&like, key, sounds, taken);
        // It is there: it was looked at above.
        let changed = self.rows.get_mut(row).into_iter();
        changed.for_each(|row| {
            row.sound = chosen.clone();
            row.set_instrument(Arc::clone(&made));
        });
    }

    /// One more made instrument for this pattern. It is called like `like`, but
    /// not like an instrument of the pattern or one that `taken` says yes to,
    /// and has a colour that is not used yet, while there is one.
    fn newcomer(
        &self,
        like: &str,
        key: PercussionKey,
        sounds: SoundList,
        taken: &dyn Fn(&str) -> bool,
    ) -> Arc<MadeInstrument> {
        let known = self.made_instruments();
        let name = Name::free(like, |name| {
            taken(name) || known.iter().any(|made| made.name.as_str() == name)
        });
        let tint = Tint::free(|tint| known.iter().any(|made| made.tint == tint));
        Arc::new(MadeInstrument {
            name,
            tint,
            key,
            sounds,
        })
    }

    /// Changes the instrument that somebody made and that a track plays, on every
    /// track that plays the same one: by what differs between `before` and `now`,
    /// as another change may have been made since `before` was looked at. Does
    /// nothing for an instrument of the kit.
    pub fn edit_instrument(&mut self, row: usize, before: &MadeInstrument, now: &MadeInstrument) {
        if let Some(current) = self.made_of(row) {
            let edited = current.with_changes(before, now);
            self.replace_instrument(&current, edited, |chosen| chosen);
        }
    }

    /// Adds a copy of the sound that a track plays to its made instrument, and
    /// has the track play it. Does nothing if there is no room.
    pub fn add_sound(&mut self, row: usize) {
        let place = self.rows.get(row).map_or(0, TrackRow::own_place);
        self.grow_instrument(row, |sounds| sounds.add_like(place));
    }

    /// Has a track of a made instrument play the WAV file at `path` as one of the
    /// sounds: the one that has it, or a new one. Returns `false` if there is no
    /// room for a new one, or the instrument is one of the kit.
    pub fn add_sound_file(&mut self, row: usize, path: &Path) -> bool {
        self.grow_instrument(row, |sounds| sounds.add_file(path.to_owned()))
    }

    /// Takes the sound at `place` from the made instrument that a track plays,
    /// but never its only one. Every track keeps the sound it had; one that
    /// played this one plays what is in its place afterwards, or the last.
    pub fn remove_sound(&mut self, row: usize, place: usize) {
        let Some(before) = self.made_of(row) else {
            return;
        };
        let mut edited = (*before).clone();
        if edited.sounds.remove(place) {
            self.replace_instrument(&before, edited, |chosen| {
                if chosen > place { chosen - 1 } else { chosen }
            });
        }
    }

    /// The place of the track that is `id`, if it is still there.
    #[must_use]
    pub fn place_of(&self, id: RowId) -> Option<usize> {
        self.rows.iter().position(|row| row.id == id)
    }

    /// The made instrument that the track at `row` plays, if it does.
    #[must_use]
    pub fn made_of(&self, row: usize) -> Option<Arc<MadeInstrument>> {
        let row = self.rows.get(row)?;
        row.instrument.made().cloned()
    }

    /// Lets `add` put a sound in the instrument of a track, or find one, and has
    /// that track play it. Returns whether there is such a sound.
    fn grow_instrument(
        &mut self,
        row: usize,
        add: impl FnOnce(&mut SoundList) -> Option<usize>,
    ) -> bool {
        let Some(before) = self.made_of(row) else {
            return false;
        };
        let mut edited = (*before).clone();
        let Some(place) = add(&mut edited.sounds) else {
            return false;
        };
        self.replace_instrument(&before, edited, |chosen| chosen);
        self.set_sound(row, SoundChoice::Builtin(place));
        true
    }

    /// Puts `edited` in the place of `before` on every track that plays it, and
    /// lets `moved` say where the sound that each had chosen is now.
    ///
    /// The same one is the one that is shared, not one that is equal: while its
    /// knobs are turned, an instrument can come to equal another one for a moment.
    fn replace_instrument(
        &mut self,
        before: &Arc<MadeInstrument>,
        edited: MadeInstrument,
        moved: impl Fn(usize) -> usize,
    ) {
        let edited = Arc::new(edited);
        for row in &mut self.rows {
            if row
                .instrument
                .made()
                .is_some_and(|made| Arc::ptr_eq(made, before))
            {
                if let SoundChoice::Builtin(chosen) = &mut row.sound {
                    *chosen = moved(*chosen);
                }
                row.set_instrument(Arc::clone(&edited));
            }
        }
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

    /// Chooses the sound a track plays. A place past the last sound becomes the last.
    pub fn set_sound(&mut self, row: usize, sound: SoundChoice) {
        if let Some(row) = self.rows.get_mut(row) {
            row.sound = sound.within(&row.instrument);
        }
    }

    /// Applies text typed into the notation field.
    ///
    /// Valid text replaces the cell. Invalid text keeps the old cell, so the
    /// music never breaks while the user is typing, and records the problem.
    /// The typed text is kept, also when it has more than [`MAX_CELL_LEN`]
    /// steps, so what is shown is what is wrong. Only text longer than
    /// [`MAX_DRAFT_LEN`] characters is cut to that many.
    pub fn set_notation(&mut self, row: usize, text: &str) {
        let Some(row) = self.rows.get_mut(row) else {
            return;
        };
        // The one place the limit is enforced for typed text: a cell has at
        // most `MAX_CELL_LEN` steps everywhere (the length buttons, the file
        // format), and a longer one could be saved but not opened again.
        if text.chars().nth(MAX_CELL_LEN).is_some() {
            row.notation = text.chars().take(MAX_DRAFT_LEN).collect();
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

#[cfg(test)]
mod model_tests;

#[cfg(test)]
mod overview_tests;

#[cfg(test)]
mod position_tests;

#[cfg(test)]
mod strip_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod wording_tests;
