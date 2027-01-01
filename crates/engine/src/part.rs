use std::borrow::Cow;

use crate::{Articulation, Hat, Instrument};

/// What a track plays, as far as the music is concerned: what it is called, and
/// the key that other music programs know it by.
///
/// The engine does not ask where a part comes from. An [`Instrument`] of the kit
/// turns into one, and so can anything that someone made up, without a change here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    name: Cow<'static, str>,
    key: PercussionKey,
    articulation: Option<Articulation>,
}

impl Part {
    /// A part called `name`.
    #[must_use]
    pub fn new(name: impl Into<Cow<'static, str>>, key: PercussionKey) -> Self {
        Self {
            name: name.into(),
            key,
            articulation: None,
        }
    }

    /// Describes how to play the part, keeping a possibly custom export note.
    #[must_use]
    pub const fn with_articulation(mut self, articulation: Option<Articulation>) -> Self {
        self.articulation = articulation;
        self
    }

    /// The playing technique, if specified.
    #[must_use]
    pub const fn articulation(&self) -> Option<Articulation> {
        self.articulation
    }

    /// How far the hi-hat is open at the stroke, independent of the sound or MIDI key.
    #[must_use]
    pub fn hat(&self) -> Option<Hat> {
        self.articulation.and_then(|stroke| stroke.info().hat)
    }

    /// The human-readable name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The technique distinguishes tracks even when the drum or note is
    /// the same. A kick and cowbell each have just one way to play them.
    #[must_use]
    pub fn label(&self) -> Cow<'_, str> {
        match self.articulation.and_then(Articulation::area) {
            None => Cow::Borrowed(self.name()),
            Some(area) => Cow::Owned(format!("{} · {area}", self.name())),
        }
    }

    pub(crate) fn same_stroke(&self, other: &Self) -> bool {
        let Self {
            name,
            key: _,
            articulation,
        } = self;
        *name == other.name && *articulation == other.articulation
    }

    /// Change the export note without changing the playing technique.
    pub const fn set_key(&mut self, key: PercussionKey) {
        self.key = key;
    }

    /// The key in the General MIDI percussion map.
    #[must_use]
    pub const fn key(&self) -> PercussionKey {
        self.key
    }
}

impl From<Instrument> for Part {
    fn from(instrument: Instrument) -> Self {
        instrument.default_stroke().into()
    }
}

impl From<Articulation> for Part {
    fn from(stroke: Articulation) -> Self {
        let info = stroke.info();
        Self::new(info.instrument.name(), info.key).with_articulation(Some(stroke))
    }
}

/// A key that General MIDI has a percussion sound for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PercussionKey(u8);

impl PercussionKey {
    /// The number of the lowest key.
    pub const FIRST: u8 = 35;
    /// The number of the highest key.
    pub const LAST: u8 = 81;

    /// The key with this number, or `None` if there is no percussion sound on it.
    #[must_use]
    pub const fn new(number: u8) -> Option<Self> {
        if number < Self::FIRST || number > Self::LAST {
            return None;
        }
        Some(Self(number))
    }

    /// Every key, from the lowest to the highest.
    pub fn all() -> impl Iterator<Item = Self> {
        (Self::FIRST..=Self::LAST).map(Self)
    }

    /// Its number, as MIDI files have it.
    #[must_use]
    pub const fn number(self) -> u8 {
        self.0
    }

    /// What General MIDI calls the sound on it.
    #[must_use]
    pub fn name(self) -> &'static str {
        let place = usize::from(self.0 - Self::FIRST);
        PERCUSSION.get(place).copied().unwrap_or_default()
    }

    /// The key of an instrument of the kit, which is known to be one.
    pub(crate) const fn of_the_kit(number: u8) -> Self {
        Self(number)
    }
}

/// The General MIDI percussion map, from [`PercussionKey::FIRST`] on.
const PERCUSSION: [&str; 47] = [
    "Acoustic Bass Drum",
    "Bass Drum 1",
    "Side Stick",
    "Acoustic Snare",
    "Hand Clap",
    "Electric Snare",
    "Low Floor Tom",
    "Closed Hi-Hat",
    "High Floor Tom",
    "Pedal Hi-Hat",
    "Low Tom",
    "Open Hi-Hat",
    "Low-Mid Tom",
    "Hi-Mid Tom",
    "Crash Cymbal 1",
    "High Tom",
    "Ride Cymbal 1",
    "Chinese Cymbal",
    "Ride Bell",
    "Tambourine",
    "Splash Cymbal",
    "Cowbell",
    "Crash Cymbal 2",
    "Vibraslap",
    "Ride Cymbal 2",
    "Hi Bongo",
    "Low Bongo",
    "Mute Hi Conga",
    "Open Hi Conga",
    "Low Conga",
    "High Timbale",
    "Low Timbale",
    "High Agogo",
    "Low Agogo",
    "Cabasa",
    "Maracas",
    "Short Whistle",
    "Long Whistle",
    "Short Guiro",
    "Long Guiro",
    "Claves",
    "Hi Wood Block",
    "Low Wood Block",
    "Mute Cuica",
    "Open Cuica",
    "Mute Triangle",
    "Open Triangle",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kit_instrument_is_a_part_with_its_name_and_key() {
        for instrument in Instrument::ALL {
            let part = Part::from(instrument);
            assert_eq!(part.name(), instrument.name());
            assert_eq!(part.key(), instrument.key());
            assert_eq!(PercussionKey::new(part.key().number()), Some(part.key()));
        }
    }

    #[test]
    fn a_part_can_be_made_up() -> Result<(), &'static str> {
        let key = PercussionKey::new(70).ok_or("70 is a percussion key")?;
        let part = Part::new("Shaker".to_owned(), key);
        assert_eq!((part.name(), part.key()), ("Shaker", key));
        Ok(())
    }

    #[test]
    fn only_the_percussion_keys_are_keys() {
        let numbers: Vec<u8> = PercussionKey::all().map(PercussionKey::number).collect();
        assert_eq!(numbers, (35..=81).collect::<Vec<u8>>());
        for number in 0..=255 {
            let known = numbers.contains(&number);
            assert_eq!(PercussionKey::new(number).is_some(), known, "{number}");
        }
    }

    #[test]
    fn every_key_has_its_general_midi_name() {
        assert_eq!(PercussionKey::all().count(), PERCUSSION.len());
        for (number, name) in [
            (35, "Acoustic Bass Drum"),
            (38, "Acoustic Snare"),
            (42, "Closed Hi-Hat"),
            (51, "Ride Cymbal 1"),
            (53, "Ride Bell"),
            (56, "Cowbell"),
            (70, "Maracas"),
            (81, "Open Triangle"),
        ] {
            let key = PercussionKey::new(number);
            assert_eq!(key.map(PercussionKey::name), Some(name));
        }
    }
}
