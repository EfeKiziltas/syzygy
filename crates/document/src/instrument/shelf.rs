//! The made instruments that any pattern can use: those that come with the app
//! and those that the user keeps.
//!
//! Both lists are files of the same form. The app's own list is
//! `assets/instruments.json` in the source code. A pattern has a copy of every
//! instrument it uses, so changing or removing one here never changes a pattern.
//! A list has no folder that the files of sounds could start from, so their
//! paths are absolute.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use syzygy_audio::Flaw;
use thiserror::Error;

use super::file::MadeInstrumentDto;
use super::{MadeInstrument, Name, SoundChecks};
use crate::files::{ReadError, lock_changes, read_limited, write_atomically};
use crate::sound_path::{self, SoundPathError};

/// The name of the user's own list in the app's own folder.
pub const FILE_NAME: &str = "instruments.json";
/// Version 2 adds Body, strokes, per-sound notes and preset naming.
const LIST_VERSION: u32 = 2;
/// The biggest list that is read, in bytes. A sound takes about 300.
const MAX_LIST_BYTES: u64 = 1024 * 1024;
/// The instruments that come with the app.
const SHIPPED: &str = include_str!("../../assets/instruments.json");
/// Where that list is in the source code, for the sound lab, which writes it.
pub const SHIPPED_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/instruments.json");

/// Which list a [`Shelf`] changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum List {
    /// The one that the user keeps.
    #[default]
    Mine,
    /// The one that comes with the app, for those who work on it.
    App,
}

impl List {
    /// What it is called within a sentence.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mine => "my instruments",
            Self::App => "the app",
        }
    }

    /// A sound shipped in the app must play without a file on the author's disk.
    fn check_files(self, made: &MadeInstrument) -> Result<(), ShelfError> {
        if self == Self::App
            && let Some(sound) = made.sounds.iter().find(|sound| sound.file.is_some())
        {
            return Err(ShelfError::LocalWav(sound.name.clone()));
        }
        Ok(())
    }
}

/// Why a list of instruments cannot be read or written.
#[derive(Debug, Error)]
pub enum ShelfError {
    /// The file could not be read.
    #[error("could not read the list of instruments: {0}")]
    Read(#[from] ReadError),
    /// The file could not be written.
    #[error("could not write the list of instruments: {0}")]
    Write(#[from] std::io::Error),
    /// The file is not a list of instruments.
    #[error("not a list of instruments: {0}")]
    Json(#[from] serde_json::Error),
    /// The file is from a later version of the app.
    #[error("the list of instruments is of version {0}, which this version does not know")]
    UnknownVersion(u32),
    /// The list has another one of this name than was shown here.
    #[error("{0} in {list} was changed elsewhere: look at it again before you change it", list = .1.name())]
    Changed(Name, List),
    /// Replacing or removing by this name would be ambiguous.
    #[error("two instruments in {list} are called {0}", list = .1.name())]
    Twice(Name, List),
    /// The app's built-in list cannot depend on a personal file.
    #[error("{0} uses a WAV file. Sounds that come with the app must use the knobs")]
    LocalWav(Name),
    /// A sound file has a path that a list cannot have.
    #[error("not a list of instruments: {0}")]
    SoundPath(#[from] SoundPathError),
    /// The list would be too big to be read again.
    #[error("there is no room for {0} in {list}: remove another one first", list = .1.name())]
    Full(Name, List),
    /// Every user would get a sound that is not good enough.
    #[error("not saved: {0} {1}")]
    Flawed(Name, Flaw),
    /// There is no place to keep one.
    #[error("there is no folder to keep instruments in")]
    NoPlace,
}

/// The file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListDto {
    version: u32,
    instruments: Vec<MadeInstrumentDto>,
}

/// Reads a list of instruments from text.
fn list_from_json(text: &[u8], destination: List) -> Result<Vec<Arc<MadeInstrument>>, ShelfError> {
    /// Just the version, so a later file is reported as such.
    #[derive(Deserialize)]
    struct Probe {
        version: u32,
    }
    let probe: Probe = serde_json::from_slice(text)?;
    if !(1..=LIST_VERSION).contains(&probe.version) {
        return Err(ShelfError::UnknownVersion(probe.version));
    }
    let list: ListDto = serde_json::from_slice(text)?;
    let mut names = HashSet::with_capacity(list.instruments.len());
    for MadeInstrumentDto(made) in &list.instruments {
        if !names.insert(made.name.as_str()) {
            return Err(ShelfError::Twice(made.name.clone(), destination));
        }
    }
    list.instruments
        .into_iter()
        .map(|MadeInstrumentDto(made)| {
            destination.check_files(&made)?;
            let made = made.map_files(|written| sound_path::from_written(written, None))?;
            Ok(Arc::new(made))
        })
        .collect()
}

/// Writes a list of instruments as text that a person can read. The path of a
/// sound file must be absolute.
fn list_to_json(instruments: &[Arc<MadeInstrument>]) -> Result<String, ShelfError> {
    let written = |made: &Arc<MadeInstrument>| {
        let made = made.map_files(|path| sound_path::to_text(path, None).map(PathBuf::from))?;
        Ok::<_, SoundPathError>(MadeInstrumentDto(Arc::new(made)))
    };
    let list = ListDto {
        version: if instruments.iter().any(|made| made.needs_new_format()) {
            LIST_VERSION
        } else {
            1
        },
        instruments: instruments.iter().map(written).collect::<Result<_, _>>()?,
    };
    let mut text = serde_json::to_string_pretty(&list)?;
    text.push('\n');
    Ok(text)
}

/// Puts `made` into `list`: in the place of the one with the same name, or at the end.
fn put(list: &mut Vec<Arc<MadeInstrument>>, made: Arc<MadeInstrument>) {
    match list.iter_mut().find(|known| known.name == made.name) {
        Some(known) => *known = made,
        None => list.push(made),
    }
}

/// The instruments to choose from besides the kit.
#[derive(Debug, Default, Clone)]
pub struct Shelf {
    checks: SoundChecks,
    shipped: Vec<Arc<MadeInstrument>>,
    own: Vec<Arc<MadeInstrument>>,
    /// Which list `own` is.
    list: List,
    /// Where `own` is kept; `None` when it cannot be.
    file: Option<PathBuf>,
}

impl Shelf {
    /// The instruments that come with the app, and the user's own from `file`.
    ///
    /// A file that cannot be read is left alone, and nothing can be kept then:
    /// writing would lose what is in it. The second value says why.
    #[must_use]
    pub fn open(file: Option<PathBuf>) -> (Self, Option<ShelfError>) {
        // A test sees to it that the app's own list can be read.
        let shipped = list_from_json(SHIPPED.as_bytes(), List::App).unwrap_or_default();
        Self::open_list(List::Mine, shipped, file)
    }

    /// Only the instruments that come with the app, from `file` in the source
    /// code, with that list as the one to change. As [`open`](Self::open)
    /// otherwise.
    #[must_use]
    pub fn open_app(file: PathBuf) -> (Self, Option<ShelfError>) {
        Self::open_list(List::App, Vec::new(), Some(file))
    }

    fn open_list(
        list: List,
        shipped: Vec<Arc<MadeInstrument>>,
        file: Option<PathBuf>,
    ) -> (Self, Option<ShelfError>) {
        let (own, file, problem) = match file
            .as_deref()
            .map(|path| read_list(path, list))
            .transpose()
        {
            Ok(own) => (own.unwrap_or_default(), file, None),
            Err(problem) => (Vec::new(), None, Some(problem)),
        };
        let shelf = Self {
            checks: SoundChecks::default(),
            shipped,
            own,
            list,
            file,
        };
        (shelf, problem)
    }

    /// Which list it changes.
    #[must_use]
    pub const fn list(&self) -> List {
        self.list
    }

    /// The instruments that come with the app.
    #[must_use]
    pub fn shipped(&self) -> &[Arc<MadeInstrument>] {
        &self.shipped
    }

    /// The instruments that the user keeps.
    #[must_use]
    pub fn own(&self) -> &[Arc<MadeInstrument>] {
        &self.own
    }

    /// Whether instruments can be kept.
    #[must_use]
    pub const fn can_keep(&self) -> bool {
        self.file.is_some()
    }

    /// The one of the user's own that is called like `made`, if there is one.
    #[must_use]
    pub fn namesake(&self, made: &MadeInstrument) -> Option<&Arc<MadeInstrument>> {
        self.own.iter().find(|known| known.name == made.name)
    }

    /// Whether any of the instruments here is called `name`.
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        let all = self.own.iter().chain(&self.shipped);
        all.into_iter().any(|made| made.name.as_str() == name)
    }

    /// Keeps `made` with the user's own, in the place of one with the same name.
    ///
    /// # Errors
    ///
    /// Returns a [`ShelfError`] if the list cannot be written or would be too
    /// big, or if another window put a different one of that name there. The list
    /// that comes with the app also refuses WAV files and any [`Flaw`]. It
    /// stays as it was then.
    pub fn keep(&mut self, made: &MadeInstrument) -> Result<(), ShelfError> {
        self.list.check_files(made)?;
        // A saved version has its own slots, just as when read back. An
        // earlier Remove or Replace must not act on this version.
        let mut saved = made.independent_copy();
        saved.sounds.settle();
        if self.list == List::App
            && let Some((sound, flaw)) = self.checks.flaw(&saved.sounds)
        {
            return Err(ShelfError::Flawed(sound.clone(), flaw));
        }
        self.change(made, Some(Arc::new(saved)))
    }

    /// Takes `made` off the user's own list.
    ///
    /// # Errors
    ///
    /// Returns a [`ShelfError`] if the list cannot be written, or if another
    /// window put a different one of that name there. It stays as it was then.
    pub fn forget(&mut self, made: &MadeInstrument) -> Result<(), ShelfError> {
        self.change(made, None)
    }

    /// Changes what the user's own list has under the name of `made`, in the file
    /// first.
    ///
    /// The file is read again before: another window may have changed it. The user
    /// decided by what this window showed, so nothing is done if that name stands
    /// for something else by now. The list is up to date afterwards.
    fn change(
        &mut self,
        made: &MadeInstrument,
        replacement: Option<Arc<MadeInstrument>>,
    ) -> Result<(), ShelfError> {
        let file = self.file.as_deref().ok_or(ShelfError::NoPlace)?;
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new("")))?;
        let _writer = lock_changes(file)?;
        let mut own = read_list(file, self.list)?;
        let found = own.iter().find(|known| known.name == made.name);
        if found != self.namesake(made) && found != replacement.as_ref() {
            self.own = own;
            return Err(ShelfError::Changed(made.name.clone(), self.list));
        }
        match replacement {
            Some(next) => put(&mut own, next),
            None => own.retain(|known| **known != *made),
        }
        let text = list_to_json(&own)?;
        // Nothing on it could be used any more, not even to take one off.
        if text.len() as u64 > MAX_LIST_BYTES {
            return Err(ShelfError::Full(made.name.clone(), self.list));
        }
        write_atomically(file, text.as_bytes())?;
        self.own = own;
        Ok(())
    }
}

/// The list in the file at `path`; an empty one if there is no file yet.
fn read_list(path: &Path, list: List) -> Result<Vec<Arc<MadeInstrument>>, ShelfError> {
    match read_limited(path, MAX_LIST_BYTES) {
        Ok(text) => list_from_json(&text, list),
        Err(ReadError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{knob, shaker};
    use crate::instrument::{MadeSound, Name, SoundList, Tint};
    use std::error::Error;
    use syzygy_audio::{Cymbal, Design};

    fn named(name: &str) -> Result<Arc<MadeInstrument>, Box<dyn Error>> {
        Ok(Arc::new(MadeInstrument {
            name: Name::new(name)?,
            ..shaker()?
        }))
    }

    #[test]
    fn the_instruments_that_come_with_the_app_can_be_read_and_tell_apart()
    -> Result<(), Box<dyn Error>> {
        let shipped = list_from_json(SHIPPED.as_bytes(), List::App)?;
        // There may be none, and what is checked here must be right all the same.
        let one = named("Of this test")?;
        let all: Vec<_> = shipped.iter().chain([&one]).collect();
        let names: HashSet<_> = all.iter().map(|made| made.name.as_str()).collect();
        assert_eq!(names.len(), all.len());
        for made in &all {
            assert_eq!(made.sounds.flaw(), None, "{}", made.name);
        }
        for sound in all.iter().flat_map(|made| made.sounds.iter()) {
            // A file of this machine would be nowhere on the next.
            assert_eq!(sound.file, None, "{}", sound.name);
        }
        // Written as the shelf writes it, so that adding one changes nothing else.
        assert_eq!(list_to_json(&shipped)?, SHIPPED);
        assert_eq!(std::fs::read_to_string(SHIPPED_FILE)?, SHIPPED);
        assert_eq!(Shelf::open(None).0.shipped(), shipped);
        Ok(())
    }

    #[test]
    fn only_the_list_of_the_app_refuses_a_sound_that_is_not_good_enough()
    -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        // The first of its two sounds is good.
        let good = shaker()?.sounds.get(0).clone();
        let quiet = MadeSound {
            name: Name::new("Hushed")?,
            design: Design::Cymbal(Cymbal {
                level: 0.1,
                seconds: 0.25,
                stick: 0.7,
                wash: 0.4,
                brightness: 0.5,
                ..Cymbal::default()
            }),
            ..good.clone()
        };
        let made = Arc::new(MadeInstrument {
            sounds: SoundList::new(vec![good, quiet])?,
            ..shaker()?
        });

        let (mut app, _) = Shelf::open_app(file.clone());
        let refused = app.keep(&made).err().ok_or("it was kept")?;
        assert_eq!(
            refused.to_string(),
            "not saved: Hushed is too quiet next to the kit: turn up its level"
        );
        assert!(app.own().is_empty() && !file.exists());
        // What somebody makes for themself may be as quiet as they like.
        Shelf::open(Some(file)).0.keep(&made)?;
        Ok(())
    }

    #[test]
    fn body_and_per_sound_notes_and_strokes_need_version_two() -> Result<(), Box<dyn Error>> {
        let plain = named("Dry")?;
        let mut resonant = named("Full")?;
        Arc::make_mut(&mut resonant).sounds.get_mut(0).design = Design::Cymbal(Cymbal {
            body: 0.6,
            level: 0.8,
            seconds: 0.25,
            stick: 0.7,
            wash: 0.4,
            brightness: 0.5,
            ..Cymbal::default()
        });
        let mut played = named("Bell")?;
        Arc::make_mut(&mut played).sounds.get_mut(0).articulation =
            Some(syzygy_engine::Articulation::RideBell);
        let mut notes = named("Two")?;
        let sounds = &mut Arc::make_mut(&mut notes).sounds;
        let place = sounds.add_like(0).ok_or("no room")?;
        sounds.get_mut(place).key = syzygy_engine::Instrument::Ride.key();
        for (instruments, expected, body) in [
            (vec![Arc::clone(&plain), Arc::clone(&resonant)], 2, None),
            (vec![resonant], 2, Some(0.6)),
            (vec![played], 2, None),
            (vec![notes], 2, None),
            (vec![plain], 1, None),
        ] {
            let text = list_to_json(&instruments)?;
            let json: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(
                json.pointer("/instruments/0/sounds/0/knobs/body"),
                body.map(serde_json::Value::from).as_ref()
            );
            assert_eq!(
                json.get("version").and_then(serde_json::Value::as_u64),
                Some(expected)
            );
            assert_eq!(list_from_json(text.as_bytes(), List::Mine)?, instruments);
        }
        Ok(())
    }

    #[test]
    fn what_is_kept_is_there_the_next_time() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("not there yet").join("instruments.json");
        let (mut shelf, problem) = Shelf::open(Some(file.clone()));
        assert!(problem.is_none() && shelf.own().is_empty() && shelf.can_keep());
        let (one, two) = (named("One")?, named("Two")?);
        shelf.keep(&one)?;
        shelf.keep(&two)?;
        assert_eq!(shelf.own(), [Arc::clone(&one), Arc::clone(&two)]);
        assert!(shelf.has("One") && !shelf.has("Three"));
        assert_eq!(Shelf::open(Some(file.clone())).0.own(), shelf.own());
        // One with the same name takes its place.
        let brown = Arc::new(MadeInstrument {
            tint: Tint::Brown,
            ..(*one).clone()
        });
        shelf.keep(&brown)?;
        assert_eq!(shelf.namesake(&one), Some(&brown));
        assert_eq!(shelf.own(), [Arc::clone(&brown), Arc::clone(&two)]);
        shelf.forget(&brown)?;
        assert!(shelf.namesake(&one).is_none());
        assert_eq!(Shelf::open(Some(file)).0.own(), [two]);
        Ok(())
    }

    #[test]
    fn a_personal_wav_stays_out_of_the_list_that_ships_with_the_app() -> Result<(), Box<dyn Error>>
    {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut shaker = shaker()?;
        shaker
            .sounds
            .add_file(folder.path().join("clap.wav"), 0)
            .ok_or("no slot")?;
        let made = Arc::new(shaker);
        let (mut app, _) = Shelf::open_app(file.clone());
        let error = app.keep(&made).err().ok_or("WAV shipped")?;
        assert!(error.to_string().contains("WAV"));
        assert!(!file.exists());
        let (mut mine, _) = Shelf::open(Some(file.clone()));
        mine.keep(&made)?;
        assert_eq!(Shelf::open(Some(file.clone())).0.own(), [made]);
        let bytes = std::fs::read(&file)?;
        let (loaded, issue) = Shelf::open_app(file.clone());
        assert_eq!(loaded.own(), []);
        assert!(issue.ok_or("WAV accepted")?.to_string().contains("WAV"));
        assert!(app.keep(named("Different")?.as_ref()).is_err());
        assert_eq!(std::fs::read(file)?, bytes);
        Ok(())
    }

    #[test]
    fn the_files_of_sounds_have_whole_paths() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let with_file = |path: PathBuf| -> Result<Arc<MadeInstrument>, Box<dyn Error>> {
            let mut made = shaker()?;
            made.sounds.add_file(path, 0);
            Ok(Arc::new(made))
        };
        let whole = [with_file(folder.path().join("clap.wav"))?];
        let text = list_to_json(&whole)?;
        assert_eq!(list_from_json(text.as_bytes(), List::Mine)?, whole);
        // There is nothing for another kind to start from.
        let relative = list_to_json(&[with_file("clap.wav".into())?]);
        assert!(matches!(relative, Err(ShelfError::SoundPath(_))));
        let text = text.replace(
            &serde_json::to_string(&folder.path().join("clap.wav"))?,
            "\"clap.wav\"",
        );
        let read = list_from_json(text.as_bytes(), List::Mine);
        assert!(matches!(read, Err(ShelfError::SoundPath(_))), "{read:?}");
        Ok(())
    }

    #[test]
    fn the_saved_knob_values_can_be_used_immediately_and_after_reopening()
    -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let (mut shelf, _) = Shelf::open(Some(file.clone()));
        let mut shaker = shaker()?;
        *knob(&mut shaker.sounds.get_mut(0).design, "level")? = 2.0;
        shelf.keep(&shaker)?;
        assert_eq!(shelf.own(), Shelf::open(Some(file.clone())).0.own());
        let saved = shelf.own().first().cloned().ok_or("no shaker")?;
        shelf.forget(&saved)?;
        assert_eq!(Shelf::open(Some(file)).0.own(), []);
        Ok(())
    }

    #[test]
    fn a_replacement_does_not_restore_something_removed_in_another_window()
    -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let old = named("Shaker")?;
        let (mut there, _) = Shelf::open(Some(file.clone()));
        there.keep(&old)?;
        let (mut here, _) = Shelf::open(Some(file.clone()));
        there.forget(&old)?;
        let new = Arc::new(MadeInstrument {
            tint: Tint::Brown,
            ..(*old).clone()
        });
        assert!(matches!(here.keep(&new), Err(ShelfError::Changed(..))));
        assert_eq!(here.own(), []);
        assert_eq!(Shelf::open(Some(file.clone())).0.own(), []);
        here.keep(&new)?;
        there.keep(&new)?;
        assert_eq!(Shelf::open(Some(file)).0.own(), [new]);
        Ok(())
    }

    #[test]
    fn repeated_trimmed_names_are_refused_on_open_and_before_replacement()
    -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let (mut here, _) = Shelf::open(Some(file.clone()));
        let twin = Arc::new(MadeInstrument {
            name: Name::new("Egg")?,
            tint: Tint::Brown,
            ..shaker()?
        });
        let text = list_to_json(&[named("Shaker")?, twin])?.replace("\"Egg\"", "\" Shaker \"");
        std::fs::write(&file, &text)?;
        let (there, problem) = Shelf::open(Some(file.clone()));
        assert!(!there.can_keep());
        assert!(
            problem
                .ok_or("no explanation")?
                .to_string()
                .contains("Shaker")
        );
        assert!(here.keep(named("Tom")?.as_ref()).is_err());
        assert_eq!(std::fs::read_to_string(file)?, text);
        Ok(())
    }

    #[test]
    fn what_another_window_kept_is_not_lost() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let (mut here, _) = Shelf::open(Some(file.clone()));
        let (mut there, _) = Shelf::open(Some(file));
        there.keep(named("There")?.as_ref())?;
        here.keep(named("Here")?.as_ref())?;
        assert_eq!(here.own(), [named("There")?, named("Here")?]);
        Ok(())
    }

    #[test]
    fn only_the_very_instrument_is_forgotten_and_not_one_of_its_name() -> Result<(), Box<dyn Error>>
    {
        let folder = tempfile::tempdir()?;
        let (mut shelf, _) = Shelf::open(Some(folder.path().join("instruments.json")));
        let mine = named("Shaker")?;
        shelf.keep(&mine)?;
        let other = MadeInstrument {
            tint: Tint::Brown,
            ..(*mine).clone()
        };
        assert!(shelf.forget(&other).is_ok());
        assert_eq!(shelf.own(), [mine]);
        Ok(())
    }

    #[test]
    fn a_problem_names_the_list_that_has_it() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let (mut mine, _) = Shelf::open(Some(file.clone()));
        let (mut app, _) = Shelf::open_app(file.clone());
        // Nothing comes with the app besides what is in that file.
        assert_eq!(app.shipped(), []);
        let changed = Arc::new(MadeInstrument {
            tint: Tint::Brown,
            ..(*named("Shaker")?).clone()
        });
        Shelf::open(Some(file)).0.keep(&changed)?;
        for (shelf, name) in [(&mut mine, "my instruments"), (&mut app, "the app")] {
            let problem = shelf
                .keep(named("Shaker")?.as_ref())
                .err()
                .ok_or("it was kept")?;
            assert_eq!(
                problem.to_string(),
                format!(
                    "Shaker in {name} was changed elsewhere: look at it again before you change it"
                )
            );
        }
        Ok(())
    }

    #[test]
    fn an_unusable_lock_is_named_and_nothing_is_written() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut shelf = Shelf::open(Some(file.clone())).0;
        let one = named("One")?;
        shelf.keep(&one)?;
        let original = std::fs::read(&file)?;
        let lock = folder.path().join(".instruments.json.lock");
        std::fs::remove_file(&lock)?;
        std::fs::create_dir(&lock)?;
        let error = shelf
            .keep(named("Two")?.as_ref())
            .err()
            .ok_or("saved without a lock")?;
        assert_eq!(std::fs::read(&file)?, original);
        assert_eq!(shelf.own(), std::slice::from_ref(&one));
        assert!(
            error.to_string().contains(".instruments.json.lock"),
            "{error}"
        );
        std::fs::remove_dir(&lock)?;
        shelf.keep(named("Two")?.as_ref())?;
        assert_eq!(Shelf::open(Some(file)).0.own(), [one, named("Two")?]);
        Ok(())
    }

    #[test]
    fn a_busy_list_refuses_both_add_and_remove_without_changing_either_copy()
    -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut shelf = Shelf::open(Some(file.clone())).0;
        let one = named("One")?;
        shelf.keep(&one)?;
        let writer = std::fs::File::options()
            .write(true)
            .open(folder.path().join(".instruments.json.lock"))?;
        writer.try_lock()?;
        for result in [shelf.keep(named("Two")?.as_ref()), shelf.forget(&one)] {
            assert!(
                matches!(result, Err(ShelfError::Write(ref e)) if e.kind() == std::io::ErrorKind::WouldBlock),
                "{result:?}"
            );
        }
        assert_eq!(shelf.own(), std::slice::from_ref(&one));
        assert_eq!(Shelf::open(Some(file.clone())).0.own(), shelf.own());
        writer.unlock()?;
        shelf.keep(named("Two")?.as_ref())?;
        shelf.forget(&one)?;
        assert_eq!(Shelf::open(Some(file)).0.own(), [named("Two")?]);
        Ok(())
    }

    #[test]
    fn what_another_window_changed_is_not_taken_away_or_replaced() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let old = named("Shaker")?;
        let new = Arc::new(MadeInstrument {
            tint: Tint::Brown,
            ..(*old).clone()
        });
        let (mut there, _) = Shelf::open(Some(file.clone()));
        // This window knows of none, and then of the old one.
        let (mut early, _) = Shelf::open(Some(file.clone()));
        there.keep(&old)?;
        let (mut late, _) = Shelf::open(Some(file.clone()));
        there.keep(&new)?;

        let changed = |result| matches!(result, Err(ShelfError::Changed(name, List::Mine)) if name == old.name);
        assert!(changed(early.keep(&old)));
        assert!(changed(late.forget(&old)));
        for shelf in [&early, &late, &Shelf::open(Some(file.clone())).0] {
            assert_eq!(shelf.own(), [Arc::clone(&new)]);
        }
        // Both have seen it now, so they can decide about it.
        early.keep(&old)?;
        assert_eq!(Shelf::open(Some(file.clone())).0.own(), [Arc::clone(&old)]);
        // What is gone already can be taken away without a word.
        there.keep(&old)?;
        there.forget(&old)?;
        early.forget(&old)?;
        assert_eq!(Shelf::open(Some(file)).0.own(), []);
        Ok(())
    }

    #[test]
    fn a_list_that_cannot_be_read_is_left_alone() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        for (text, expected) in [
            ("{ oops", "not a list of instruments"),
            (r#"{ "version": 0, "sets": [] }"#, "is of version 0"),
            (r#"{ "version": 3, "sets": [] }"#, "is of version 3"),
        ] {
            std::fs::write(&file, text)?;
            let (mut shelf, problem) = Shelf::open(Some(file.clone()));
            let problem = problem.map(|problem| problem.to_string());
            assert!(problem.is_some_and(|problem| problem.contains(expected)));
            assert!(!shelf.can_keep());
            assert!(matches!(
                shelf.keep(named("New")?.as_ref()),
                Err(ShelfError::NoPlace)
            ));
            assert_eq!(std::fs::read_to_string(&file)?, text);
        }
        // A folder is not a list either.
        let (_, problem) = Shelf::open(Some(folder.path().to_owned()));
        assert!(matches!(problem, Some(ShelfError::Read(_))));
        Ok(())
    }

    #[test]
    fn a_list_never_gets_too_big_to_be_read() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let file = folder.path().join("instruments.json");
        let mut full = shaker()?;
        while full.sounds.add_like(0).is_some() {}
        let numbered = |number: usize| {
            Arc::new(MadeInstrument {
                name: Name::free(&number.to_string(), |_| false),
                ..full.clone()
            })
        };
        let list: Vec<_> = (0..400).map(numbered).collect();
        // As many as fit.
        let one = list_to_json(list.get(..1).ok_or("none")?)?.len() as u64;
        let room = usize::try_from(MAX_LIST_BYTES / one)?;
        std::fs::write(&file, list_to_json(list.get(..room).ok_or("too few")?)?)?;
        let (mut shelf, problem) = Shelf::open(Some(file.clone()));
        assert!(problem.is_none(), "{problem:?}");
        let mut rest = list.iter().skip(room);
        let refused = rest.find_map(|next| shelf.keep(next).err());
        assert!(
            matches!(refused, Some(ShelfError::Full(_, List::Mine))),
            "{refused:?}"
        );
        assert!(shelf.own().len() >= room);
        assert_eq!(Shelf::open(Some(file)).0.own(), shelf.own());
        // Taking one off makes room.
        shelf.forget(list.first().ok_or("none")?)?;
        shelf.keep(named("New")?.as_ref())?;
        Ok(())
    }

    #[test]
    fn a_list_that_cannot_be_written_stays_as_it_was() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let blocked = folder.path().join("a file");
        let file = blocked.join("instruments.json");
        let (mut shelf, _) = Shelf::open(Some(file));
        std::fs::write(&blocked, "in the way")?;
        assert!(shelf.keep(named("New")?.as_ref()).is_err());
        assert_eq!(shelf.own(), []);
        Ok(())
    }
}
