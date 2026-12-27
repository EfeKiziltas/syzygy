//! What a track can play: an instrument of the kit, or one that somebody made.
//!
//! The rest of the app asks a [`TrackInstrument`] for what it needs (a name, a
//! part for the engine, the sounds to choose from) and does not look at which
//! of the two it is.

pub(crate) mod file;
pub mod kit;
pub mod shelf;
pub mod sounds;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use syzygy_audio::Design;
use syzygy_engine::{Instrument, Part};
use thiserror::Error;

use crate::files::is_direction_control;
use kit::{Kit, Preset};

pub use sounds::{MadeSound, SoundChecks, SoundId, SoundList, SoundListError};

/// What a name is made of when nothing of what was wanted can be seen.
const UNNAMED: &str = "Unnamed";

/// The instrument of a track.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackInstrument {
    /// One of the kit, whose sounds come with the app.
    Kit(Instrument),
    /// One that somebody made, which has its sounds with it. Shared, as every
    /// undo step and every track that plays it has a copy.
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

    /// Its own sounds, in the order a menu shows them.
    #[must_use]
    pub fn sounds(&self) -> &SoundList {
        match self {
            Self::Kit(instrument) => Kit::shipped().sounds(*instrument),
            Self::Made(made) => &made.sounds,
        }
    }

    /// The kit spells out where to strike. A player's own names are shown verbatim.
    #[must_use]
    pub fn sound_label(&self, variant: usize) -> std::borrow::Cow<'_, str> {
        let sound = self.sounds().get(variant);
        match self {
            Self::Kit(_) => sound.kit_label(),
            Self::Made(_) => std::borrow::Cow::Borrowed(sound.name.as_str()),
        }
    }

    /// What the sound at `variant` plays: its file if it has one. A `variant` past
    /// the last one is the last one.
    #[must_use]
    pub fn voice(&self, variant: usize) -> Voice {
        let sound = self.sounds().get(variant);
        let file = sound.file.clone();
        file.map_or(Voice::Own(sound.design), Voice::File)
    }

    /// The musical part of this sound, including the stroke behind a WAV.
    #[must_use]
    pub fn part(&self, variant: usize) -> Part {
        let sound = self.sounds().get(variant);
        let part = match self {
            Self::Kit(instrument) => Part::new(instrument.name(), sound.key),
            Self::Made(made) => Part::new(made.part_name(sound), sound.key),
        };
        part.with_articulation(sound.articulation)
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

impl PartialEq<Instrument> for TrackInstrument {
    fn eq(&self, other: &Instrument) -> bool {
        matches!(self, Self::Kit(instrument) if instrument == other)
    }
}

/// What a track sounds like.
#[derive(Debug, Clone, PartialEq)]
pub enum Voice {
    /// A synthesised sound of its instrument. Two that are equal sound the same.
    Own(Design),
    /// A WAV file.
    File(PathBuf),
}

/// An instrument that somebody made.
#[derive(Debug, Clone, PartialEq)]
pub struct MadeInstrument {
    /// What it is called.
    pub name: Name,
    /// The colour its tracks are drawn in.
    pub tint: Tint,
    /// The sounds to choose from.
    pub sounds: SoundList,
}

impl MadeInstrument {
    /// Take a sound list off the shelf into an independent draft. Subsequent
    /// tracks using the draft share it, and Undo preserves its slot identities.
    #[must_use]
    pub fn independent_copy(&self) -> Self {
        Self {
            name: self.name.clone(),
            tint: self.tint,
            sounds: self.sounds.independent_copy(),
        }
    }

    /// Two strokes in the same instrument can both be called Edge, or have
    /// no area at all. Name the drum too when the player has mixed families.
    fn part_name(&self, sound: &MadeSound) -> String {
        let family = |sound: &MadeSound| sound.articulation.map(|stroke| stroke.info().instrument);
        if let Some(drum) = family(sound)
            && self.sounds.iter().any(|other| family(other) != Some(drum))
        {
            return format!("{} · {drum}", self.name);
        }
        self.name.to_string()
    }

    /// Start with the chosen sound, including its name, stroke and MIDI note.
    /// Both the editor and Sound Lab pass the kit they are listening to.
    #[must_use]
    pub fn from_preset(
        kit: &Kit,
        start: Preset,
        in_use: &[Arc<Self>],
        taken: &dyn Fn(&str) -> bool,
    ) -> Self {
        Self::newcomer(
            &TrackInstrument::Kit(start.instrument),
            SoundList::from(start.sound(kit).clone()),
            in_use,
            taken,
        )
    }

    /// Avoid the names on the shelf as well as the names and colours already in play.
    pub(crate) fn newcomer(
        source: &TrackInstrument,
        sounds: SoundList,
        in_use: &[Arc<Self>],
        taken: &dyn Fn(&str) -> bool,
    ) -> Self {
        let like = match source {
            TrackInstrument::Kit(instrument) => format!("My {instrument}"),
            TrackInstrument::Made(made) => made.name.to_string(),
        };
        let name = Name::free(&like, |name| {
            taken(name) || in_use.iter().any(|made| made.name.as_str() == name)
        });
        let tint = Tint::free(|tint| in_use.iter().any(|made| made.tint == tint));
        Self { name, tint, sounds }
    }

    /// The same instrument with the paths of its sound files put through `map`,
    /// as when it is written to a file or read from one.
    ///
    /// # Errors
    ///
    /// Returns the first error of `map`.
    pub(crate) fn map_files<E>(
        &self,
        map: impl Fn(&Path) -> Result<PathBuf, E>,
    ) -> Result<Self, E> {
        let mut made = self.clone();
        for file in made.sounds.files_mut() {
            *file = map(file)?;
        }
        Ok(made)
    }

    /// This instrument with everything that differs between `before` and `now`
    /// as it is in `now`. The rest stays, as somebody may have changed it in
    /// another place since `before`. Edits follow the sound the player saw,
    /// even after another track removed a sound or reused its name. Adding
    /// and removing sounds are separate operations on the model.
    #[must_use]
    pub fn with_changes(&self, before: &Self, now: &Self) -> Self {
        let mut made = self.clone();
        let mut related = false;
        for (id, old) in before.sounds.identified() {
            let Some(source) = now.sounds.place_of(id) else {
                continue;
            };
            let Some(place) = made.sounds.place_of(id) else {
                continue;
            };
            related = true;
            let now = now.sounds.get(source);
            if old == now {
                continue;
            }
            let rename = old.name != now.name && !made.sounds.has(now.name.as_str());
            let sound = made.sounds.get_mut(place);
            if rename {
                sound.name.clone_from(&now.name);
                sound.use_preset_name = now.use_preset_name;
            } else if old.name == now.name && sound.name == old.name {
                change(
                    &mut sound.use_preset_name,
                    &old.use_preset_name,
                    &now.use_preset_name,
                );
            }
            change(&mut sound.key, &old.key, &now.key);
            change(
                &mut sound.articulation,
                &old.articulation,
                &now.articulation,
            );
            change(&mut sound.file, &old.file, &now.file);
            sound.design = sound.design.with_changes(old.design, now.design);
        }
        // A caller can supply a value read back from disk for a name or
        // colour change. Its sounds have fresh IDs. A different instrument
        // with no common sound must never inherit either edit.
        if related || self == before {
            change(&mut made.name, &before.name, &now.name);
            change(&mut made.tint, &before.tint, &now.tint);
        }
        made
    }
}

/// Makes `value` what it is `now`, if that is not what it was `before`.
fn change<T: Clone + PartialEq>(value: &mut T, before: &T, now: &T) {
    if before != now {
        value.clone_from(now);
    }
}

/// The name of a made instrument or of one of its sounds: not empty, short
/// enough for every place that shows it, and on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

/// Why a text cannot be a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NameError {
    /// There is nothing in it that can be seen.
    #[error("a name is needed")]
    Empty,
    /// It would not fit beside the tracks of the overview.
    #[error("a name has at most {} characters", Name::MAX_LEN)]
    TooLong,
    /// It has a line break, or something else that is not seen but changes the text.
    #[error("a name is one line of plain text")]
    NotPlain,
}

impl Name {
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
        if text.chars().any(changes_text) {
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
    ///
    /// Any text will do: what a name cannot have is left out, and it is
    /// "Unnamed" if nothing that can be seen is left.
    #[must_use]
    pub fn free(wanted: &str, taken: impl Fn(&str) -> bool) -> Self {
        let plain: String = wanted.chars().filter(|one| !changes_text(*one)).collect();
        let plain = plain.trim();
        let mut name = String::new();
        for number in 1..=u32::MAX {
            let suffix = if number == 1 {
                String::new()
            } else {
                format!(" {number}")
            };
            let room = Self::MAX_LEN.saturating_sub(suffix.len());
            let cut = |text: &str| {
                let start: String = text.chars().take(room).collect();
                start.trim_end().to_owned()
            };
            let mut start = cut(plain);
            if start.chars().all(is_unseen) {
                start = cut(UNNAMED);
            }
            name = format!("{start}{suffix}");
            if !taken(&name) {
                break;
            }
        }
        Self(name)
    }
}

/// Whether a character does more to a text than add to it, so that a name
/// cannot have it.
fn changes_text(one: char) -> bool {
    one.is_control() || is_direction_control(one) || matches!(one, '\u{2028}' | '\u{2029}')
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

impl fmt::Display for Name {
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
    pub const ALL: [Self; 6] =
        syzygy_engine::all_variants!(Tint: Sand, Indigo, Forest, Crimson, Silver, Brown);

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
    pub(crate) fn from_id(id: &str) -> Option<Self> {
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

    #[test]
    fn a_kit_instrument_answers_for_the_kit() {
        for kit in Instrument::ALL {
            let instrument = TrackInstrument::from(kit);
            assert_eq!(instrument, kit);
            assert_eq!(instrument.name(), kit.name());
            assert_eq!(instrument.part(0), Part::from(kit));
            assert_eq!(instrument.sounds(), Kit::shipped().sounds(kit));
            assert!(instrument.made().is_none());
        }
    }

    #[test]
    fn a_made_instrument_answers_for_itself() -> Result<(), Box<dyn std::error::Error>> {
        let made = Arc::new(shaker()?);
        let instrument = TrackInstrument::from(Arc::clone(&made));
        assert_eq!(instrument.name(), "Shaker");
        assert_eq!(instrument.sounds(), &made.sounds);
        assert_eq!(instrument.voice(0), Voice::Own(made.sounds.get(0).design));
        assert_eq!(instrument.made(), Some(&made));
        assert_ne!(instrument, Instrument::Kick);
        let part = instrument.part(0);
        assert_eq!((part.name(), part.key().number()), ("Shaker", 70));
        Ok(())
    }

    #[test]
    fn what_a_track_sounds_like_is_not_its_name_or_its_colour()
    -> Result<(), Box<dyn std::error::Error>> {
        let kick = TrackInstrument::from(Instrument::Kick);
        let last = kick.sounds().last();
        assert_eq!(kick.voice(usize::MAX), kick.voice(last));
        assert_ne!(kick.voice(0), kick.voice(last));
        let made = shaker()?;
        let renamed = MadeInstrument {
            name: Name::new("Maraca")?,
            tint: Tint::Brown,
            ..made.clone()
        };
        let mut other = made.clone();
        other.sounds.get_mut(0).design = Kit::shipped().start(Instrument::Tom);
        let voice = |made: &MadeInstrument| TrackInstrument::from(Arc::new(made.clone())).voice(0);
        assert_eq!(voice(&made), voice(&renamed));
        assert_eq!(
            voice(&other),
            Voice::Own(Kit::shipped().start(Instrument::Tom))
        );
        // The file is heard, and not the knobs that stand in for it.
        other.sounds.get_mut(0).file = Some("clap.wav".into());
        assert_eq!(voice(&other), Voice::File("clap.wav".into()));
        Ok(())
    }

    #[test]
    fn a_name_is_short_plain_and_not_empty() {
        let name = |text| Name::new(text).map(|name| name.to_string());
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
    fn a_name_that_is_cut_at_a_space_is_a_name() {
        let name = Name::free("Thirteen char x", |_| false);
        assert_eq!(Name::new(name.as_str()), Ok(name));
        // The other character that ends a line.
        assert_eq!(Name::new("a\u{2029}b"), Err(NameError::NotPlain));
    }

    #[test]
    fn a_name_that_is_taken_gets_a_number() {
        let free =
            |wanted, taken: &[&str]| Name::free(wanted, |name| taken.contains(&name)).to_string();
        assert_eq!(free("My kick", &[]), "My kick");
        assert_eq!(free("My kick", &["My kick", "My kick 2"]), "My kick 3");
        assert_eq!(free("My long instrument", &[]), "My long instru");
        assert_eq!(
            free("My long instrument", &["My long instru"]),
            "My long inst 2"
        );
    }

    #[test]
    fn a_sound_with_a_file_plays_it_and_keeps_its_own_sound_to_stand_in()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut made = shaker()?;
        made.sounds.add_file("/clap.wav".into(), 0);
        let instrument = TrackInstrument::from(Arc::new(made));
        assert_eq!(instrument.sounds().names(), ["Dry", "clap"]);
        assert_eq!(instrument.voice(1), Voice::File("/clap.wav".into()));
        let sounds = instrument.sounds();
        assert_eq!(sounds.get(1).design, sounds.get(0).design);
        Ok(())
    }

    #[test]
    fn a_free_name_is_a_name_whatever_was_wanted() {
        let free = |wanted: &str| Name::free(wanted, |name| name == "Unnamed").to_string();
        assert_eq!(free(" two\nlines "), "twolines");
        for unseen in ["", " \u{200B} ", "\u{202E}\n"] {
            assert_eq!(free(unseen), "Unnamed 2", "{unseen:?}");
        }
        // What can be seen is past what fits beside a number.
        let late = format!("{}a", "\u{200B}".repeat(13));
        assert_eq!(
            Name::free(&late, |name| !name.starts_with("Unnamed")).as_str(),
            "Unnamed 2"
        );
    }

    proptest::proptest! {
        #[test]
        fn any_text_gives_a_name_that_can_be_one(
            letters in proptest::collection::vec(proptest::prelude::any::<char>(), 0..30),
            taken in 0_usize..12,
        ) {
            let wanted: String = letters.into_iter().collect();
            let asked = std::cell::Cell::new(0);
            let name = Name::free(&wanted, |_| {
                asked.set(asked.get() + 1);
                asked.get() <= taken
            });
            proptest::prop_assert_eq!(Name::new(name.as_str()), Ok(name));
        }
    }

    #[test]
    fn tints_have_names_of_their_own_and_are_handed_out_in_turn() {
        let order = ["Sand", "Indigo", "Forest", "Crimson", "Silver", "Brown"];
        assert_eq!(Tint::ALL.map(Tint::name), order);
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
