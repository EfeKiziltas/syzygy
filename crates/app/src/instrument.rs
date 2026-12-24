//! What a track can play: an instrument of the kit, or one that somebody made.
//!
//! The rest of the app asks a [`TrackInstrument`] for what it needs (a name, a
//! part for the engine, the sounds to choose from) and does not look at which
//! of the two it is.

pub mod file;
pub mod shelf;

use std::fmt;
use std::sync::Arc;

use syzygy_audio::{Design, SoundSet, builtin_names, builtin_sound, last_builtin};
use syzygy_engine::{Instrument, Part, PercussionKey};
use thiserror::Error;

use crate::files::is_direction_control;

/// What the only sound of a made instrument is called.
const OWN_SOUND: &str = "As made";

/// The instrument of a track.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackInstrument {
    /// One of the kit, with its list of built-in sounds.
    Kit(Instrument),
    /// One that somebody made, with one sound of its own. Shared, as every undo
    /// step and every track that plays it has a copy.
    Made(Arc<MadeInstrument>),
}

impl TrackInstrument {
    /// The human-readable name.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Self::Kit(instrument) => instrument.name(),
            Self::Made(made) => made.name.as_str(),
        }
    }

    /// The names of its own sounds, in the order a menu shows them.
    #[must_use]
    pub fn sound_names(&self) -> Vec<&'static str> {
        match self {
            Self::Kit(instrument) => builtin_names(*instrument).collect(),
            Self::Made(_) => vec![OWN_SOUND],
        }
    }

    /// The place of the last of its own sounds, counted from 0.
    #[must_use]
    pub fn last_sound(&self) -> usize {
        match self {
            Self::Kit(instrument) => last_builtin(*instrument),
            Self::Made(_) => 0,
        }
    }

    /// One of its own sounds. A `variant` past the last one is the last one.
    #[must_use]
    pub fn own_sound(&self, variant: usize) -> OwnSound {
        match self {
            Self::Kit(instrument) => OwnSound::Builtin(*instrument, variant.min(self.last_sound())),
            Self::Made(made) => OwnSound::Made(made.design),
        }
    }

    /// The instrument that somebody made, if it is one.
    #[must_use]
    pub const fn made(&self) -> Option<&Arc<MadeInstrument>> {
        match self {
            Self::Kit(_) => None,
            Self::Made(made) => Some(made),
        }
    }
}

impl From<Instrument> for TrackInstrument {
    fn from(instrument: Instrument) -> Self {
        Self::Kit(instrument)
    }
}

impl From<Arc<MadeInstrument>> for TrackInstrument {
    fn from(made: Arc<MadeInstrument>) -> Self {
        Self::Made(made)
    }
}

impl From<&TrackInstrument> for Part {
    fn from(instrument: &TrackInstrument) -> Self {
        match instrument {
            TrackInstrument::Kit(instrument) => (*instrument).into(),
            TrackInstrument::Made(made) => Self::new(made.name.as_str().to_owned(), made.key),
        }
    }
}

impl PartialEq<Instrument> for TrackInstrument {
    fn eq(&self, other: &Instrument) -> bool {
        matches!(self, Self::Kit(instrument) if instrument == other)
    }
}

/// A sound that comes with an instrument and has to be synthesised. Two that
/// are equal sound the same.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OwnSound {
    /// A sound of the kit, by its instrument and its place in the list.
    Builtin(Instrument, usize),
    /// The sound of a made instrument.
    Made(Design),
}

impl OwnSound {
    /// Makes it. This takes some milliseconds; [`builtin_sound`] remembers the
    /// sounds of the kit, and nobody remembers the others.
    #[must_use]
    pub fn sounds(&self, sample_rate: u32) -> SoundSet {
        match self {
            Self::Builtin(instrument, variant) => builtin_sound(*instrument, *variant, sample_rate),
            Self::Made(design) => design.sounds(sample_rate),
        }
    }
}

/// An instrument that somebody made.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeInstrument {
    /// What it is called.
    pub name: InstrumentName,
    /// The colour its tracks are drawn in.
    pub tint: Tint,
    /// The key that exported MIDI files play it on.
    pub key: PercussionKey,
    /// What makes its sound.
    pub design: Design,
}

/// The name of a made instrument: not empty, short enough for every place that
/// shows it, and on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstrumentName(String);

/// Why a text cannot be the name of an instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NameError {
    /// There is nothing in it that can be seen.
    #[error("an instrument needs a name")]
    Empty,
    /// It would not fit beside the tracks of the overview.
    #[error(
        "the name of an instrument has at most {} characters",
        InstrumentName::MAX_LEN
    )]
    TooLong,
    /// It has a line break, or something else that is not seen but changes the text.
    #[error("the name of an instrument is one line of plain text")]
    NotPlain,
}

impl InstrumentName {
    /// The most characters a name has.
    pub const MAX_LEN: usize = 14;

    /// Makes a name of `text`, without the spaces around it.
    ///
    /// # Errors
    ///
    /// Returns a [`NameError`] if the text cannot be a name.
    pub fn new(text: &str) -> Result<Self, NameError> {
        let text = text.trim();
        if text.chars().all(is_unseen) {
            return Err(NameError::Empty);
        }
        if text.chars().any(|one| {
            one.is_control() || is_direction_control(one) || matches!(one, '\u{2028}' | '\u{2029}')
        }) {
            return Err(NameError::NotPlain);
        }
        if text.chars().nth(Self::MAX_LEN).is_some() {
            return Err(NameError::TooLong);
        }
        Ok(Self(text.to_owned()))
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// A name that is like `wanted`, cut to fit, and that `taken` says no to:
    /// "Kick", then "Kick 2", "Kick 3" and so on.
    #[must_use]
    pub fn free(wanted: &str, taken: impl Fn(&str) -> bool) -> Self {
        let mut name = String::new();
        for number in 1..=u32::MAX {
            let suffix = if number == 1 {
                String::new()
            } else {
                format!(" {number}")
            };
            let room = Self::MAX_LEN.saturating_sub(suffix.len());
            let start: String = wanted.chars().take(room).collect();
            name = format!("{}{suffix}", start.trim_end());
            if !taken(&name) {
                break;
            }
        }
        Self(name)
    }
}

/// Whether a character leaves no mark: a space, or one that only does something
/// to those beside it, such as the ones that join two emoji into one.
fn is_unseen(one: char) -> bool {
    one.is_whitespace()
        || matches!(
            one,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{115F}'
                | '\u{1160}'
                | '\u{17B4}'
                | '\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200D}'
                | '\u{2060}'..='\u{206F}'
                | '\u{2800}'
                | '\u{3164}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{E0000}'..='\u{E0FFF}'
        )
}

impl fmt::Display for InstrumentName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The colour of a made instrument, by name: what it looks like depends on the
/// theme. None of them is the colour of an instrument of the kit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tint {
    /// A pale yellow.
    Sand,
    /// A cool grey.
    Silver,
    /// A deep blue.
    Indigo,
    /// A warm brown.
    Brown,
    /// A dark red.
    Crimson,
    /// A dark green.
    Forest,
}

impl Tint {
    /// Every tint, in the order a menu shows them.
    pub const ALL: [Self; 6] = [
        Self::Sand,
        Self::Indigo,
        Self::Forest,
        Self::Crimson,
        Self::Silver,
        Self::Brown,
    ];

    /// The human-readable name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sand => "Sand",
            Self::Silver => "Silver",
            Self::Indigo => "Indigo",
            Self::Brown => "Brown",
            Self::Crimson => "Crimson",
            Self::Forest => "Forest",
        }
    }

    /// The name that saved files use. It never changes after a release.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Sand => "sand",
            Self::Silver => "silver",
            Self::Indigo => "indigo",
            Self::Brown => "brown",
            Self::Crimson => "crimson",
            Self::Forest => "forest",
        }
    }

    /// The tint with this [`id`](Self::id), if there is one.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tint| tint.id() == id)
    }

    /// The first tint that `used` says no to, or the first of all when every one is used.
    #[must_use]
    pub fn free(used: impl Fn(Self) -> bool) -> Self {
        let unused = Self::ALL.into_iter().find(|tint| !used(*tint));
        unused.unwrap_or(Self::Sand)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::shaker;
    use syzygy_audio::Drum;

    #[test]
    fn a_kit_instrument_answers_for_the_kit() {
        for kit in Instrument::ALL {
            let instrument = TrackInstrument::from(kit);
            assert_eq!(instrument, kit);
            assert_eq!(instrument.name(), kit.name());
            assert_eq!(Part::from(&instrument), Part::from(kit));
            assert!(
                builtin_names(kit).eq(instrument.sound_names()),
                "{kit} has other sounds"
            );
            assert_eq!(instrument.last_sound(), last_builtin(kit));
            assert!(instrument.made().is_none());
        }
    }

    #[test]
    fn a_made_instrument_answers_for_itself() -> Result<(), Box<dyn std::error::Error>> {
        let made = Arc::new(shaker()?);
        let instrument = TrackInstrument::from(Arc::clone(&made));
        assert_eq!(instrument.name(), "Shaker");
        assert_eq!(instrument.sound_names(), ["As made"]);
        assert_eq!(instrument.last_sound(), 0);
        assert_eq!(instrument.made(), Some(&made));
        assert_ne!(instrument, Instrument::Kick);
        let part = Part::from(&instrument);
        assert_eq!((part.name(), part.key().number()), ("Shaker", 70));
        Ok(())
    }

    #[test]
    fn own_sounds_that_are_equal_sound_the_same() -> Result<(), Box<dyn std::error::Error>> {
        let kick = TrackInstrument::from(Instrument::Kick);
        assert_eq!(
            kick.own_sound(usize::MAX),
            kick.own_sound(kick.last_sound())
        );
        assert_eq!(
            kick.own_sound(1).sounds(8_000),
            builtin_sound(Instrument::Kick, 1, 8_000)
        );
        // The name and the colour are not heard, the design is.
        let made = shaker()?;
        let renamed = MadeInstrument {
            name: InstrumentName::new("Maraca")?,
            tint: Tint::Brown,
            ..made.clone()
        };
        let other = MadeInstrument {
            design: Design::Drum(Drum::TOM),
            ..made.clone()
        };
        let sound =
            |made: &MadeInstrument| TrackInstrument::from(Arc::new(made.clone())).own_sound(0);
        assert_eq!(sound(&made), sound(&renamed));
        assert_ne!(sound(&made), sound(&other));
        assert_eq!(
            sound(&other).sounds(8_000),
            Design::Drum(Drum::TOM).sounds(8_000)
        );
        Ok(())
    }

    #[test]
    fn a_name_is_short_plain_and_not_empty() {
        let name = |text| InstrumentName::new(text).map(|name| name.to_string());
        assert_eq!(name("  Low tom "), Ok("Low tom".to_owned()));
        assert_eq!(name("ääääääääääääää"), Ok("ääääääääääääää".to_owned()));
        assert_eq!(name("   "), Err(NameError::Empty));
        assert_eq!(name("fifteen letters"), Err(NameError::TooLong));
        assert_eq!(name("two\nlines"), Err(NameError::NotPlain));
        assert_eq!(name("back\u{202E}wards"), Err(NameError::NotPlain));
        assert_eq!(name("two\u{2028}lines"), Err(NameError::NotPlain));
        for unseen in ["\u{200B}", "\u{3164}", " \u{FEFF} \u{2060}"] {
            assert_eq!(name(unseen), Err(NameError::Empty), "{unseen:?}");
        }
        // They are fine beside something that can be seen.
        let joined = "\u{1F469}\u{200D}\u{1F3A4}";
        assert_eq!(name(joined), Ok(joined.to_owned()));
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let free = |wanted, taken: &[&str]| {
            InstrumentName::free(wanted, |name| taken.contains(&name)).to_string()
        };
        assert_eq!(free("My kick", &[]), "My kick");
        assert_eq!(free("My kick", &["My kick", "My kick 2"]), "My kick 3");
        assert_eq!(free("My long instrument", &[]), "My long instru");
        assert_eq!(
            free("My long instrument", &["My long instru"]),
            "My long inst 2"
        );
    }

    #[test]
    fn tints_have_names_of_their_own_and_are_handed_out_in_turn() {
        for tint in Tint::ALL {
            assert_eq!(Tint::from_id(tint.id()), Some(tint));
            assert_eq!(tint.name().to_lowercase(), tint.id());
        }
        assert_eq!(Tint::from_id("beige"), None);
        assert_eq!(Tint::free(|_| false), Tint::Sand);
        assert_eq!(Tint::free(|tint| tint == Tint::Sand), Tint::Indigo);
        assert_eq!(Tint::free(|_| true), Tint::Sand);
    }
}
