//! The sounds of a made instrument. Each has a name of its own, and there is
//! always at least one.

use std::borrow::Cow;
use std::iter::once;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use syzygy_audio::{Design, Flaw};
use syzygy_engine::{Articulation, PercussionKey};
use thiserror::Error;

use super::{Name, change};
use crate::files::display_stem;

/// One sound of a made instrument.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeSound {
    /// What it is called.
    pub name: Name,
    /// Loading another preset also loads its name until the player gives
    /// this sound a name. A numbered copy inherits the same choice.
    pub use_preset_name: bool,
    /// A known playing technique, or none for an unrelated sound.
    pub articulation: Option<Articulation>,
    /// The General MIDI note for this particular sound.
    pub key: PercussionKey,
    /// Where the knobs stand. With a [`file`](Self::file) it stands in while
    /// that cannot be loaded, and is heard when the file is taken off again.
    pub design: Design,
    /// The WAV file that it plays instead, if it has one.
    pub file: Option<PathBuf>,
}

impl MadeSound {
    /// Choose a playing technique and start on its usual MIDI note. Selecting
    /// the same technique again or clearing it keeps a note chosen by hand.
    pub fn set_articulation(&mut self, next: Option<Articulation>) {
        if next != self.articulation
            && let Some(stroke) = next
        {
            self.key = stroke.info().key;
        }
        self.articulation = next;
    }

    /// Name the playing area as well as the tone. A kit name such as
    /// "Edge closed" already says everything in "Edge · Closed".
    #[must_use]
    pub fn kit_label(&self) -> Cow<'_, str> {
        let name = self.name.as_str();
        let Some(area) = self.articulation.and_then(Articulation::area) else {
            return Cow::Borrowed(name);
        };
        let repeats_area = name.split_whitespace().all(|word| {
            area.split_whitespace()
                .any(|part| part.eq_ignore_ascii_case(word))
        });
        if repeats_area {
            Cow::Borrowed(area)
        } else {
            Cow::Owned(format!("{area} · {name}"))
        }
    }

    /// One that plays the WAV file at `path`, named after it.
    #[must_use]
    pub(crate) fn of_file(path: PathBuf, like: &Self, taken: impl Fn(&str) -> bool) -> Self {
        Self {
            name: Name::free(&display_stem(&path), taken),
            use_preset_name: false,
            design: like.design,
            file: Some(path),
            articulation: like.articulation,
            key: like.key,
        }
    }
}

/// A sound keeps its identity across edits and moves in this session.
/// Copies and replacements get a new one, even if a name is reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SoundId(u64);

impl SoundId {
    fn fresh() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone)]
struct Slot {
    // Merge a preset into the same slot, but retire actions for its old sound.
    origin: SoundId,
    sound_id: SoundId,
    sound: MadeSound,
}

impl Slot {
    fn new(sound: MadeSound) -> Self {
        let id = SoundId::fresh();
        Self {
            origin: id,
            sound_id: id,
            sound,
        }
    }
}

impl PartialEq for Slot {
    fn eq(&self, other: &Self) -> bool {
        // Like RowId, this is editor state, never part of a saved sound.
        self.sound == other.sound
    }
}

/// The sounds of one instrument, in the order a menu shows them: at least one
/// and at most [`MAX`](Self::MAX).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundList {
    /// The one that is always there.
    first: Slot,
    /// Those after it.
    more: Vec<Slot>,
}

/// Designs that have passed the six-rate listening checks in the sound lab.
/// Keep only the settings on one instrument. No audio or file state is cached.
#[derive(Debug, Default, Clone)]
pub struct SoundChecks {
    passed: Vec<Design>,
}

impl SoundChecks {
    pub(super) fn flaw<'a>(&mut self, sounds: &'a SoundList) -> Option<(&'a Name, Flaw)> {
        self.check(sounds, |design| Flaw::of(|rate| design.sounds(rate)))
    }

    fn check<'a>(
        &mut self,
        sounds: &'a SoundList,
        mut listen: impl FnMut(Design) -> Option<Flaw>,
    ) -> Option<(&'a Name, Flaw)> {
        self.passed
            .retain(|d| sounds.iter().any(|sound| sound.design == *d));
        for sound in sounds.iter() {
            if !self.passed.contains(&sound.design) {
                if let Some(flaw) = listen(sound.design) {
                    return Some((&sound.name, flaw));
                }
                self.passed.push(sound.design);
            }
        }
        None
    }
}

/// Why some sounds cannot be the sounds of an instrument.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SoundListError {
    /// There is none.
    #[error("an instrument needs a sound")]
    Empty,
    /// More than a menu has room for.
    #[error("an instrument has at most {} sounds", SoundList::MAX)]
    TooMany,
    /// Two could not be told apart.
    #[error("two sounds of an instrument are called {0}")]
    Twice(Name),
}

impl From<MadeSound> for SoundList {
    fn from(first: MadeSound) -> Self {
        Self {
            first: Slot::new(first),
            more: Vec::new(),
        }
    }
}

impl SoundList {
    /// The most sounds an instrument has.
    pub const MAX: usize = 16;

    /// The list of `sounds`, in their order.
    ///
    /// # Errors
    ///
    /// Returns a [`SoundListError`] if there are none or too many of them, or
    /// two have the same name.
    pub fn new(sounds: Vec<MadeSound>) -> Result<Self, SoundListError> {
        if sounds.len() > Self::MAX {
            return Err(SoundListError::TooMany);
        }
        let mut sounds = sounds.into_iter().map(Slot::new);
        let first = sounds.next().ok_or(SoundListError::Empty)?;
        let list = Self {
            first,
            more: sounds.collect(),
        };
        list.check_names()?;
        Ok(list)
    }

    /// The public editing API can change names after construction.
    pub(super) fn check_names(&self) -> Result<(), SoundListError> {
        for (place, sound) in self.iter().enumerate() {
            if self
                .iter()
                .take(place)
                .any(|other| other.name == sound.name)
            {
                return Err(SoundListError::Twice(sound.name.clone()));
            }
        }
        Ok(())
    }

    fn slots(&self) -> impl Iterator<Item = &Slot> {
        once(&self.first).chain(&self.more)
    }

    /// An independent instrument starts with the same sounds, without inheriting
    /// drafts for the original. Ordinary clones for edits and Undo keep the IDs.
    pub(crate) fn independent_copy(&self) -> Self {
        Self {
            first: Slot::new(self.first.sound.clone()),
            more: self
                .more
                .iter()
                .map(|s| Slot::new(s.sound.clone()))
                .collect(),
        }
    }

    /// Merge edits to surviving sounds. A preset keeps the slot that connects
    /// two views of the instrument, but retires edits to the old sound.
    /// Returns whether any slot was shared, for instrument-wide name and colour.
    pub(super) fn merge_edits(&mut self, before: &Self, now: &Self) -> bool {
        let mut related = false;
        for old in before.slots() {
            let Some(source) = now.slots().find(|s| s.origin == old.origin) else {
                continue;
            };
            let Some(place) = self.slots().position(|s| s.origin == old.origin) else {
                continue;
            };
            related = true;
            if self.id(place) != old.sound_id {
                continue;
            }
            let replaced = old.sound_id != source.sound_id;
            let (old, now) = (&old.sound, &source.sound);
            if !replaced && old == now {
                continue;
            }
            let rename = old.name != now.name && !self.has(now.name.as_str());
            let slot = self.slot_mut(place);
            slot.sound_id = source.sound_id;
            let MadeSound {
                name: sound_name,
                use_preset_name,
                articulation,
                key,
                design,
                file,
            } = &mut slot.sound;
            if rename {
                sound_name.clone_from(&now.name);
                *use_preset_name = now.use_preset_name;
            } else if old.name == now.name && *sound_name == old.name {
                change(use_preset_name, &old.use_preset_name, &now.use_preset_name);
            }
            change(key, &old.key, &now.key);
            change(articulation, &old.articulation, &now.articulation);
            change(file, &old.file, &now.file);
            *design = if replaced {
                now.design
            } else {
                design.with_changes(old.design, now.design)
            };
        }
        related
    }

    /// The identity of the sound returned by [`get`](Self::get).
    #[must_use]
    pub fn id(&self, place: usize) -> SoundId {
        self.slot(place).sound_id
    }

    /// The slot keeps its identity across moves and preset loads. Use
    /// [`id`](Self::id) for a queued action or a lookup with [`place_of`](Self::place_of).
    #[must_use]
    pub fn slot_id(&self, place: usize) -> SoundId {
        self.slot(place).origin
    }

    /// Where this sound is now, if still present.
    #[must_use]
    pub fn place_of(&self, id: SoundId) -> Option<usize> {
        self.slots().position(|s| s.sound_id == id)
    }

    /// Whether every position still holds the same sound, possibly retuned.
    #[must_use]
    pub fn same_sound_ids(&self, other: &Self) -> bool {
        self.slots()
            .map(|s| s.sound_id)
            .eq(other.slots().map(|s| s.sound_id))
    }

    /// Every sound, in order.
    pub fn iter(&self) -> impl Iterator<Item = &MadeSound> {
        self.slots().map(|s| &s.sound)
    }

    pub(super) fn iter_mut(&mut self) -> impl Iterator<Item = &mut MadeSound> {
        once(&mut self.first)
            .chain(&mut self.more)
            .map(|s| &mut s.sound)
    }

    /// Compare and keep the values the file will actually contain. Distinct
    /// knob inputs can settle on the same end of a slider.
    pub(super) fn settle(&mut self) {
        for sound in self.iter_mut() {
            sound.design = sound.design.settled();
        }
    }

    /// How many there are.
    #[must_use]
    pub fn count(&self) -> usize {
        self.more.len() + 1
    }

    /// The place of the last one, counted from 0.
    #[must_use]
    pub fn last(&self) -> usize {
        self.more.len()
    }

    /// The sound at `place`. A place past the last one is the last one.
    #[must_use]
    pub fn get(&self, place: usize) -> &MadeSound {
        &self.slot(place).sound
    }

    fn slot(&self, place: usize) -> &Slot {
        let after_first = place.min(self.last()).checked_sub(1);
        after_first
            .and_then(|index| self.more.get(index))
            .unwrap_or(&self.first)
    }

    /// The sound at `place`, to change. A place past the last one is the last one.
    pub fn get_mut(&mut self, place: usize) -> &mut MadeSound {
        &mut self.slot_mut(place).sound
    }

    /// Retire pending actions when a preset replaces a sound in its slot.
    /// Ordinary knob changes keep the sound's identity.
    pub fn mark_replaced(&mut self, place: usize) {
        self.slot_mut(place).sound_id = SoundId::fresh();
    }

    fn slot_mut(&mut self, place: usize) -> &mut Slot {
        let after_first = place.min(self.last()).checked_sub(1);
        after_first
            .and_then(|index| self.more.get_mut(index))
            .unwrap_or(&mut self.first)
    }

    /// Their names, in the order a menu shows them.
    #[must_use]
    pub fn names(&self) -> Vec<&str> {
        self.iter().map(|sound| sound.name.as_str()).collect()
    }

    /// What keeps them from coming with the app: the first sound that has a [`Flaw`],
    /// and which one. A sound file is not looked at.
    #[must_use]
    pub fn flaw(&self) -> Option<(&Name, Flaw)> {
        SoundChecks::default().flaw(self)
    }

    /// The paths of the sounds that play a file, to change.
    pub(super) fn files_mut(&mut self) -> impl Iterator<Item = &mut PathBuf> {
        self.iter_mut().filter_map(|sound| sound.file.as_mut())
    }

    /// Adds a copy of the sound at `place`, under a name of its own. Returns
    /// where it is, or `None` if there is no room.
    pub fn add_like(&mut self, place: usize) -> Option<usize> {
        self.add_copy(self.get(place).clone())
    }

    /// Append a sound, keeping its name if it is free. Returns the new slot
    /// or `None` if this list is full.
    pub fn add_copy(&mut self, like: MadeSound) -> Option<usize> {
        if !self.has(like.name.as_str()) {
            return self.push(like);
        }
        let name = Name::free(self.family(like.name.as_str()), |name| self.has(name));
        self.push(MadeSound { name, ..like })
    }

    /// Reuses a WAV for the same stroke, note and stand-in, or adds it with
    /// the settings at `place`. Returns its place, or `None` if full.
    pub fn add_file(&mut self, path: PathBuf, place: usize) -> Option<usize> {
        let place = place.min(self.last());
        let like = self.get(place);
        // A duplicate may have a name of its own.
        if like.file.as_ref() == Some(&path) {
            return Some(place);
        }
        let known = self.iter().position(|sound| {
            sound.file.as_ref() == Some(&path)
                && sound.articulation == like.articulation
                && sound.key == like.key
                && sound.design == like.design
        });
        if known.is_some() {
            return known;
        }
        let sound = MadeSound::of_file(path, like, |name| self.has(name));
        self.push(sound)
    }

    /// Takes away the sound at `place`. Says no for a place that has none, and
    /// for the only one.
    pub fn remove(&mut self, place: usize) -> bool {
        if self.more.is_empty() || place > self.last() {
            return false;
        }
        match place.checked_sub(1) {
            Some(index) => {
                self.more.remove(index);
            }
            None => self.first = self.more.remove(0),
        }
        true
    }

    /// What a copy of the sound called `name` is named after: "Deep" for
    /// "Deep 2" while there is a "Deep", so that it becomes "Deep 3".
    fn family<'a>(&self, name: &'a str) -> &'a str {
        name.rsplit_once(' ')
            .filter(|(first, number)| number.parse::<u32>().is_ok() && self.has(first))
            .map_or(name, |(first, _)| first)
    }

    pub(super) fn has(&self, name: &str) -> bool {
        self.iter().any(|sound| sound.name.as_str() == name)
    }

    fn push(&mut self, sound: MadeSound) -> Option<usize> {
        if self.count() >= Self::MAX {
            return None;
        }
        self.more.push(Slot::new(sound));
        Some(self.last())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::kit::Kit;
    use std::error::Error;
    use syzygy_engine::Instrument;

    /// "Deep", then copies of it.
    fn deep(count: usize) -> SoundList {
        let mut sounds = SoundList::from(Kit::shipped().sounds(Instrument::Kick).get(0).clone());
        for _ in 1..count {
            sounds.add_like(0);
        }
        sounds
    }

    #[test]
    fn a_lab_save_rechecks_only_new_or_failed_designs_and_keeps_one_list() {
        let mut sounds = Kit::shipped().sounds(Instrument::Ride).clone();
        let mut checks = SoundChecks::default();
        let mut heard = Vec::new();
        let mut listen = |design| {
            heard.push(design);
            None
        };
        assert_eq!(checks.check(&sounds, &mut listen), None);
        assert_eq!(checks.check(&sounds, &mut listen), None);
        // A new name and note have no bearing on the samples.
        let sound = sounds.get_mut(0);
        sound.name = Name::free("Bright again", |_| false);
        sound.key = Instrument::Snare.key();
        assert_eq!(checks.check(&sounds, listen), None);
        assert_eq!(heard.len(), sounds.count());

        let new = Kit::shipped().start(Instrument::Tom);
        sounds.get_mut(0).design = new;
        for _ in 0..2 {
            assert_eq!(
                checks.check(&sounds, |d| {
                    assert_eq!(d, new);
                    Some(Flaw::Quiet)
                }),
                Some((&sounds.get(0).name, Flaw::Quiet))
            );
        }
        let mut heard = Vec::new();
        let mut listen = |design| {
            heard.push(design);
            None
        };
        assert_eq!(checks.check(&sounds, &mut listen), None);
        assert_eq!(checks.check(&deep(1), listen), None);
        assert_eq!(heard, [new, deep(1).get(0).design]);
        assert_eq!(checks.passed.len(), 1);
    }

    #[test]
    fn the_same_wav_can_play_two_strokes_or_two_notes() -> Result<(), Box<dyn Error>> {
        let mut sounds = deep(2);
        let first = sounds.add_file("/same.wav".into(), 0).ok_or("no first")?;
        assert_eq!(sounds.add_file("/same.wav".into(), 1), Some(first));
        sounds.get_mut(1).articulation = Some(Articulation::RideBow);
        let second = sounds.add_file("/same.wav".into(), 1).ok_or("no second")?;
        assert_ne!(first, second);
        assert_eq!(sounds.get(second).articulation, Some(Articulation::RideBow));
        sounds.get_mut(1).key = Instrument::Ride.key();
        let third = sounds.add_file("/same.wav".into(), 1).ok_or("no third")?;
        assert_ne!(third, second);
        assert_eq!(sounds.get(third).key.number(), 51);
        assert_eq!(sounds.add_file("/same.wav".into(), 1), Some(third));
        Ok(())
    }

    #[test]
    fn reloading_a_wav_preserves_its_fallback_and_the_chosen_copy() -> Result<(), Box<dyn Error>> {
        let mut snares = Kit::shipped().sounds(Instrument::Snare).clone();
        let path = PathBuf::from("/hit.wav");
        let crack = snares.add_file(path.clone(), 0).ok_or("no crack")?;
        let fat = snares.add_file(path.clone(), 1).ok_or("no fat")?;
        assert_eq!(snares.get(crack).key, snares.get(fat).key);
        assert_eq!(snares.get(crack).articulation, snares.get(fat).articulation);
        assert_eq!(snares.get(crack).design, snares.get(0).design);
        assert_eq!(snares.get(fat).design, snares.get(1).design);
        assert_ne!(crack, fat);
        assert_eq!(snares.add_file(path.clone(), 1), Some(fat));
        let copy = snares.add_like(fat).ok_or("no copy")?;
        assert_eq!(snares.add_file(path, copy), Some(copy));
        Ok(())
    }

    #[test]
    fn a_copy_and_a_file_get_names_of_their_own() {
        let mut sounds = deep(2);
        assert_eq!(sounds.names(), ["Deep", "Deep 2"]);
        sounds.get_mut(1).design = Kit::shipped().start(Instrument::Ride);
        assert_eq!(sounds.add_like(1), Some(2));
        assert_eq!(sounds.get(2).design, sounds.get(1).design);
        assert_eq!(sounds.add_file("/sounds/Deep.wav".into(), 0), Some(3));
        let file = sounds.get(3);
        assert_eq!(file.name.as_str(), "Deep 4");
        assert_eq!(file.design, sounds.get(0).design);
        // The same file is not there twice.
        assert_eq!(sounds.add_file("/sounds/Deep.wav".into(), 0), Some(3));
        assert_eq!(sounds.names(), ["Deep", "Deep 2", "Deep 3", "Deep 4"]);
        // A number that is part of a name stays.
        sounds.get_mut(3).name = Name::free("Kit 808", |_| false);
        sounds.add_like(3);
        assert_eq!(sounds.get(4).name.as_str(), "Kit 808 2");
    }

    #[test]
    fn a_place_past_the_end_is_the_last_one() {
        let mut sounds = deep(3);
        assert_eq!(sounds.get(usize::MAX).name.as_str(), "Deep 3");
        assert_eq!(sounds.get_mut(usize::MAX).name.as_str(), "Deep 3");
        assert_eq!(sounds.get_mut(0).name.as_str(), "Deep");
        assert_eq!((sounds.count(), sounds.last()), (3, 2));
    }

    #[test]
    fn there_is_always_a_sound_and_never_too_many() {
        let mut sounds = deep(SoundList::MAX);
        assert_eq!(sounds.count(), SoundList::MAX);
        assert_eq!(sounds.add_like(0), None);
        assert_eq!(sounds.add_file("/clap.wav".into(), 0), None);
        assert!(!sounds.remove(SoundList::MAX));
        let mut sounds = deep(3);
        assert!(sounds.remove(1));
        assert_eq!(sounds.names(), ["Deep", "Deep 3"]);
        assert!(sounds.remove(0));
        assert_eq!(sounds.names(), ["Deep 3"]);
        assert!(!sounds.remove(0));
    }

    #[test]
    fn a_list_is_checked_when_it_is_made() -> Result<(), Box<dyn Error>> {
        let sounds: Vec<_> = deep(3).iter().cloned().collect();
        assert_eq!(SoundList::new(sounds.clone())?, deep(3));
        assert_eq!(SoundList::new(Vec::new()), Err(SoundListError::Empty));
        let first = sounds.first().ok_or("no sound")?.clone();
        let twice = SoundList::new(vec![first.clone(), first.clone()]);
        assert_eq!(twice, Err(SoundListError::Twice(first.name.clone())));
        // Each is compared with all before it, and it is that name which is told.
        let last = sounds.last().ok_or("no sound")?.clone();
        let mut later = sounds.clone();
        later.push(last.clone());
        assert_eq!(SoundList::new(later), Err(SoundListError::Twice(last.name)));
        let many = SoundList::new(vec![first; SoundList::MAX + 1]);
        assert_eq!(many, Err(SoundListError::TooMany));
        Ok(())
    }
}
