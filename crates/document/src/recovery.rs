//! A copy of the pattern for when the app ends without asking.
//!
//! A crash and an empty battery end the app at once, and so does the system on
//! a quit from the Dock menu, a logout or a shutdown (see `README.md`). The
//! copy is on disk while there are changes that would be lost, and the next
//! launch offers to bring them back.

use std::fs::TryLockError;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::files::{self, FileLock};
use crate::model::Model;

use crate::storage::{self, StorageError};

/// The name of the copy in the app's own folder.
pub const FILE_NAME: &str = "recovery.json";

/// The file whose lock says which Syzygy keeps the copy, next to the copy.
const LOCK_NAME: &str = "recovery.lock";
const FALLBACK_NAME: &str = "recovery-session.json";
const KEPT: &str = "recovery-kept";

/// How long after a change the copy is written.
pub const COPY_DELAY: Duration = Duration::from_secs(5);

/// How long after a copy that could not be written the next try is.
pub const RETRY_DELAY: Duration = Duration::from_mins(1);

/// How many copies that cannot be read are kept. With more than that something
/// else is wrong, and the next one stays where it is.
const MAX_KEPT: u32 = 99;

/// What the copy with this number that cannot be read is called, next to the one
/// that is offered.
fn kept_name(number: u32) -> String {
    match number {
        1 => format!("{KEPT}.json"),
        _ => format!("{KEPT}-{number}.json"),
    }
}

/// The first of those names that is free next to the copy at `path`.
fn free_name(path: &Path) -> Option<String> {
    (1..=MAX_KEPT).map(kept_name).find(|name| {
        let found = path.with_file_name(name).symlink_metadata();
        found.is_err_and(|error| error.kind() == ErrorKind::NotFound)
    })
}

/// Takes all of those names, so that a copy cannot be moved.
///
/// # Errors
///
/// When one of the files cannot be written.
#[cfg(any(test, feature = "test-support"))]
pub fn take_all_names(path: &Path) -> std::io::Result<()> {
    (1..=MAX_KEPT).try_for_each(|number| std::fs::write(path.with_file_name(kept_name(number)), ""))
}

/// Where a session keeps its own copy, next to a copy at `path` that is [`Found::Blocked`].
fn fallback_path(path: &Path) -> PathBuf {
    path.with_file_name(FALLBACK_NAME)
}

/// Every path that can hold recovery state, including copies kept aside.
pub(crate) fn reserved_paths(folder: &Path) -> impl Iterator<Item = PathBuf> {
    [FILE_NAME, LOCK_NAME, FALLBACK_NAME]
        .into_iter()
        .map(|name| folder.join(name))
        .chain((1..=MAX_KEPT).map(|n| folder.join(kept_name(n))))
}

/// What [`read`] found.
#[derive(Debug, PartialEq)]
pub enum Found {
    /// There is no copy to offer.
    Nothing,
    /// A pattern to offer.
    Pattern(Model),
    /// A copy that cannot be read, which has this name now.
    Kept(String),
    /// An unreadable copy or a symbolic link that must stay in place.
    Blocked,
}

/// The copy that one run of the app keeps.
#[derive(Debug, Default)]
pub struct RecoveryCopy {
    /// Where it is kept; `None` when this run keeps no copy.
    path: Option<PathBuf>,
    /// The files that are not to be saved over, by this or another running Syzygy.
    own: Vec<PathBuf>,
    /// Locked for as long as this lives. The system lets go of the lock when the
    /// app ends in any way.
    _lock: Option<FileLock>,
    /// What the copy on disk holds.
    holds: Option<Model>,
    /// The last try to write it did not work.
    failing: bool,
    /// When the copy is written next, if it is behind.
    due: Option<Instant>,
}

impl RecoveryCopy {
    fn needs_write(&self, wanted: &Model) -> bool {
        self.holds.as_ref() != Some(wanted)
    }

    /// Takes note of what the copy has to hold now: `None` when no copy is
    /// needed, which removes it at once. Anything else is written
    /// [`COPY_DELAY`] after the copy first fell behind, however many changes
    /// follow, and tried again every [`RETRY_DELAY`] while that does not work.
    pub fn keep(&mut self, wanted: Option<&Model>, now: Instant) {
        if self.path.is_none() {
            return;
        }
        let behind = wanted.is_some_and(|model| self.needs_write(model));
        if behind {
            if now < *self.due.get_or_insert(now + COPY_DELAY) {
                return;
            }
        } else if wanted.is_some() && self.due.is_none() && !self.failing {
            // An unchanged frame must not check the disk. Undo cancelling a
            // pending write and an explicit flush still check the copy.
            return;
        }
        self.write_now(wanted);
        self.due = self.failing.then(|| now + RETRY_DELAY);
    }

    /// Makes the copy hold `wanted` without waiting, or removes it for `None`.
    pub fn write_now(&mut self, wanted: Option<&Model>) {
        self.due = None;
        self.failing = false;
        let Some(path) = &self.path else {
            return;
        };
        match wanted {
            Some(_) if path.is_symlink() => {
                self.holds = None;
                self.failing = true;
            }
            Some(model) if self.needs_write(model) => match write(path, model) {
                Ok(()) => self.holds = Some(model.clone()),
                Err(_) => self.failing = true,
            },
            Some(_) => {}
            None => {
                if self.holds.take().is_some() {
                    remove(path);
                }
            }
        }
    }

    /// How long until the copy is to be written, if it is to be.
    #[must_use]
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        self.due.map(|due| due.saturating_duration_since(now))
    }

    /// Whether the copy is not on disk because it could not be written.
    #[must_use]
    pub fn is_failing(&self) -> bool {
        self.failing
    }

    /// Whether this run keeps a copy and it could be written as things are now.
    fn can_be_written(&self) -> bool {
        self.path.as_deref().is_some_and(files::can_be_written)
    }

    /// Whether Quit can keep these playable edits for recovery.
    /// When no write will take place, check the file itself. Someone may
    /// have moved or replaced it since the last successful copy.
    #[must_use]
    pub fn can_offer(&self, wanted: &Model) -> bool {
        let Some(path) = self.path.as_deref() else {
            return false;
        };
        (self.needs_write(wanted)
            && self.can_be_written()
            && storage::save_text(path, wanted).is_ok())
            || (!path.is_symlink() && matches!(storage::file_matches(path, wanted), Ok(true)))
    }

    /// Whether `path` is a file that the app keeps for the copy, also when it is
    /// spelt with other capitals: on most Macs that is the same file.
    #[must_use]
    pub fn owns(&self, path: &Path) -> bool {
        let target = files::destination(path);
        self.own.iter().any(|own| {
            files::same_destination(own, path)
                || files::same_destination(&files::destination(own), &target)
        })
    }
}

/// The recovery offer and the copy this run can safely keep, even if an
/// unreadable one had to stay where it was.
pub struct Startup {
    /// The copy of this run.
    pub copy: RecoveryCopy,
    /// A pattern that still needs a Restore or Discard decision.
    pub offer: Option<Model>,
    /// Why the ordinary recovery location was unavailable.
    pub warning: Option<String>,
    /// Another Syzygy owns the files for next launch, or the lock
    /// is unsafe and this run must leave them alone just like a second one.
    pub is_second: bool,
}

/// A linked or inaccessible lock may belong to another window. Keep recovery
/// available where locking is unsupported or the lock cannot be created.
fn claim(path: &Path) -> Result<Option<FileLock>, &'static str> {
    let _ = path.parent().map(std::fs::create_dir_all);
    match FileLock::open(path) {
        Err(TryLockError::WouldBlock) => Err(
            "Another Syzygy was open when this one started, so this one keeps no copy of unsaved changes",
        ),
        Err(_) if path.is_symlink() => {
            Err("The recovery lock is a link. Syzygy cannot keep a copy of unsaved changes")
        }
        Err(TryLockError::Error(error))
            if error.kind() == ErrorKind::PermissionDenied
                && !matches!(path.try_exists(), Ok(false)) =>
        {
            Err(
                "Syzygy cannot access the recovery lock. This window cannot keep a draft for next time. Save to a file to keep your work",
            )
        }
        result => Ok(result.ok()),
    }
}

/// Takes the lock next to `primary`, if there is a folder for it, and resolves
/// the primary and fallback copies before the window opens.
#[must_use]
pub fn prepare(primary: Option<PathBuf>) -> Startup {
    let Some(primary) = primary else {
        return Startup {
            copy: RecoveryCopy::default(),
            offer: None,
            warning: None,
            is_second: false,
        };
    };
    let lock = primary.with_file_name(LOCK_NAME);
    let own = vec![fallback_path(&primary), primary.clone(), lock.clone()];
    let held = match claim(&lock) {
        Ok(held) => held,
        Err(warning) => {
            return Startup {
                copy: RecoveryCopy {
                    own,
                    ..RecoveryCopy::default()
                },
                offer: None,
                warning: Some(warning.to_owned()),
                is_second: true,
            };
        }
    };
    let (path, found, warning) = find(primary);
    let offer = match found {
        Found::Pattern(model) => Some(model),
        _ => None,
    };
    Startup {
        copy: RecoveryCopy {
            own,
            path,
            _lock: held,
            holds: offer.clone(),
            ..RecoveryCopy::default()
        },
        offer,
        warning,
        is_second: false,
    }
}

/// Where this run keeps its copy, what is there, and why it is not at
/// `primary` or not as it was.
fn find(primary: PathBuf) -> (Option<PathBuf>, Found, Option<String>) {
    match read_or_adopt(&primary) {
        Found::Blocked => {
            let own = fallback_path(&primary);
            match read(&own) {
                Found::Blocked => (
                    None,
                    Found::Nothing,
                    Some(
                        "Recovery copies that this version cannot read were left in place; \
                         this session keeps no copy"
                            .to_owned(),
                    ),
                ),
                found => (
                    Some(own),
                    found,
                    Some(
                        "A recovery copy that this version cannot read was left in place; \
                         this session keeps its own copy as recovery-session.json"
                            .to_owned(),
                    ),
                ),
            }
        }
        Found::Kept(name) => {
            let warning =
                format!("A recovery copy that this version cannot read was kept as {name}");
            (Some(primary), Found::Nothing, Some(warning))
        }
        found => (Some(primary), found, None),
    }
}

/// Writes `model` to `path`, making its folder first.
///
/// # Errors
///
/// The error of [`storage::save`], or [`StorageError::Io`] when the folder
/// cannot be made or the copy is a symbolic link.
pub fn write(path: &Path, model: &Model) -> Result<(), StorageError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let text = storage::save_text(path, model)?;
    Ok(files::write_exact(path, text.as_bytes())?)
}

/// What is kept at `path`. A file that this version cannot read may still hold
/// the only copy of someone's work: a newer version may have written it, with an
/// instrument or a setting that this one does not know. It is moved to a name of
/// its own, so that neither the copy of this session nor a later one can overwrite
/// it. If it cannot be moved it stays where it is, and the caller must not write
/// or remove it. A symbolic link is always left in place.
#[must_use]
pub fn read(path: &Path) -> Found {
    // Neither offer someone else's pattern as a draft nor move its link.
    if path.is_symlink() {
        return Found::Blocked;
    }
    if !path.exists() {
        return Found::Nothing;
    }
    match storage::load(path) {
        Ok(model) => Found::Pattern(model),
        Err(_) => match free_name(path) {
            Some(name) if std::fs::rename(path, path.with_file_name(&name)).is_ok() => {
                Found::Kept(name)
            }
            _ => Found::Blocked,
        },
    }
}

/// What is kept at `path`, as [`read`] tells it. When there is nothing, a copy
/// that an earlier session had to keep at [`fallback_path`] is moved to `path`
/// and read: another copy was in its way then, and is gone now.
///
/// Only when there is nothing: while another copy is still at `path`, or was
/// just moved aside, the session's copy waits for a later launch, so that no
/// copy is ever put in the place of another.
fn read_or_adopt(path: &Path) -> Found {
    let fallback = fallback_path(path);
    match read(path) {
        Found::Nothing if !fallback.is_symlink() && std::fs::rename(fallback, path).is_ok() => {
            read(path)
        }
        found => found,
    }
}

/// Removes the copy at `path`, if any.
fn remove(path: &Path) {
    // Nothing to do if it is already gone or cannot be removed: it is only offered again.
    if !path.is_symlink() {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_link_cannot_redirect_either_recovery_copy() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let target = directory.path().join("elsewhere.json");
        std::os::unix::fs::symlink(&target, &path)?;
        let mut startup = prepare(Some(path.clone()));
        assert!(startup.offer.is_none());
        assert!(!target.exists());
        let model = Model::default();
        startup.copy.write_now(Some(&model));
        let fallback = fallback_path(&path);
        assert_eq!(storage::load(&fallback)?, model);
        assert!(path.is_symlink());

        std::fs::rename(&fallback, &target)?;
        std::os::unix::fs::symlink(&target, &fallback)?;
        assert!(!startup.copy.can_be_written());
        assert!(!startup.copy.can_offer(&model));
        startup.copy.write_now(Some(&at_tempo(81)));
        assert!(startup.copy.is_failing());
        // Undo cannot bring back the copy that was replaced by the link.
        let now = Instant::now();
        startup.copy.keep(Some(&model), now);
        assert!(startup.copy.is_failing());
        assert!(startup.copy.wait(now).is_some());
        assert_eq!(storage::load(&target)?, model);
        drop(startup);
        let blocked = prepare(Some(path));
        assert!(blocked.offer.is_none());
        assert!(!blocked.copy.can_offer(&model));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn recovery_neither_adopts_nor_removes_a_link_to_another_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let fallback = fallback_path(&path);
        let song = directory.path().join("song.json");
        storage::save(&song, &at_tempo(105))?;
        std::os::unix::fs::symlink(&song, &fallback)?;
        let mut startup = prepare(Some(path.clone()));
        assert!(fallback.is_symlink());
        assert!(startup.offer.is_none());
        startup.copy.write_now(Some(&at_tempo(155)));
        assert_eq!(storage::load(&path)?, at_tempo(155));

        std::fs::remove_file(&path)?;
        std::os::unix::fs::symlink(&song, &path)?;
        startup.copy.write_now(None);
        assert!(path.is_symlink());
        assert_eq!(storage::load(&song)?, at_tempo(105));
        Ok(())
    }

    #[test]
    fn a_cached_copy_is_not_an_offer_if_the_file_changed_or_disappeared()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let mut copy = prepare(Some(path.clone())).copy;
        let mut wanted = crate::fixtures::four_tracks();
        wanted.rows.first_mut().ok_or("no track")?.sound.file = Some("kick.wav".into());
        copy.write_now(Some(&wanted));
        assert!(copy.can_offer(&wanted));

        let mut other = wanted.clone();
        other.set_notation(0, "Xxx");
        write(&path, &other)?;
        assert!(!copy.can_offer(&wanted));
        std::fs::remove_file(&path)?;
        assert!(!copy.can_offer(&wanted));
        Ok(())
    }

    #[test]
    fn a_written_copy_is_read_back_and_removed() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // The folder is made on the way.
        let path = directory.path().join("Syzygy").join("recovery.json");
        let mut model = crate::fixtures::four_tracks();
        model.set_notation(0, "Xx.x");
        write(&path, &model)?;
        assert_eq!(read(&path), Found::Pattern(model));
        remove(&path);
        assert!(!path.exists());
        assert_eq!(read(&path), Found::Nothing);
        Ok(())
    }

    #[test]
    fn whatever_cannot_be_read_is_kept_and_not_offered() -> Result<(), Box<dyn Error>> {
        // The second is a pattern of a newer version that did not count as a new
        // format, with an instrument and a setting that this one does not know.
        let newer = r#"{"version":1,"bpm":100,"swing":2,"tracks":[{"instrument":"gong","cell":"X","step":"sixteenth"}]}"#;
        for text in ["not a pattern", newer] {
            let directory = tempfile::tempdir()?;
            let path = directory.path().join(FILE_NAME);
            std::fs::write(&path, text)?;
            assert_eq!(read(&path), Found::Kept(kept_name(1)));
            assert!(!path.exists());
            let kept = path.with_file_name("recovery-kept.json");
            assert_eq!(std::fs::read_to_string(kept)?, text);
        }
        Ok(())
    }

    #[test]
    fn a_copy_from_a_newer_version_is_not_offered_but_is_moved_aside() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        let names = [
            "recovery-kept.json",
            "recovery-kept-2.json",
            "recovery-kept-3.json",
        ];
        // None takes the place of an older one.
        let texts = [r#"{ "version": 99 }"#, "not a pattern", "{}"];
        for (name, text) in names.into_iter().zip(texts) {
            std::fs::write(&path, text)?;
            assert_eq!(read(&path), Found::Kept(name.to_owned()));
            assert!(!path.exists());
        }
        for (name, text) in names.into_iter().zip(texts) {
            assert_eq!(std::fs::read_to_string(directory.path().join(name))?, text);
        }
        Ok(())
    }

    #[test]
    fn a_copy_that_cannot_be_moved_aside_stays_where_it_is() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        take_all_names(&path)?;
        std::fs::write(&path, r#"{ "version": 99 }"#)?;
        assert_eq!(read(&path), Found::Blocked);
        assert_eq!(std::fs::read_to_string(&path)?, r#"{ "version": 99 }"#);
        Ok(())
    }

    #[test]
    fn a_copy_left_by_a_blocked_session_is_found_once_the_way_is_free() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        let session = fallback_path(&path);
        let mut model = crate::fixtures::four_tracks();
        model.cycle_step(0, 1);

        // Nothing anywhere: nothing is found, and nothing appears.
        assert_eq!(read_or_adopt(&path), Found::Nothing);
        assert!(!path.exists());

        // The session's copy alone: it is moved into place and offered.
        write(&session, &model)?;
        assert_eq!(read_or_adopt(&path), Found::Pattern(model.clone()));
        assert!(path.exists());
        assert!(!session.exists());

        // While a copy is in place, the session's copy waits.
        write(&session, &Model::default())?;
        assert_eq!(read_or_adopt(&path), Found::Pattern(model));
        assert!(session.exists());

        // A copy that was just moved aside is not followed by the session's
        // copy at once, which could then take the place of the kept one.
        std::fs::write(&path, r#"{ "version": 99 }"#)?;
        assert_eq!(read_or_adopt(&path), Found::Kept(kept_name(1)));
        assert!(session.exists());
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn the_copy_of_a_session_lies_next_to_the_blocked_one() {
        assert_eq!(
            fallback_path(Path::new("/data/syzygy/recovery.json")),
            PathBuf::from("/data/syzygy/recovery-session.json")
        );
    }

    #[test]
    fn a_copy_cannot_be_written_where_there_is_no_folder() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // A file is in the way of the folder.
        let blocker = directory.path().join("blocker");
        std::fs::write(&blocker, "")?;
        assert!(write(&blocker.join("recovery.json"), &Model::default()).is_err());
        // A path without a folder part still goes to `save`, which refuses a path with no name.
        assert!(write(Path::new("/"), &Model::default()).is_err());
        Ok(())
    }

    /// A pattern that differs from the default one by its tempo.
    fn at_tempo(bpm: u16) -> Model {
        Model {
            bpm: syzygy_engine::Tempo::clamped(bpm),
            ..Model::default()
        }
    }

    /// The copy of a first run in `directory`.
    fn first_run(directory: &Path) -> RecoveryCopy {
        prepare(Some(directory.join(FILE_NAME))).copy
    }

    #[test]
    fn the_copy_is_written_a_delay_after_the_first_change() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let mut copy = first_run(directory.path());
        let start = Instant::now();
        assert_eq!(copy.wait(start), None);

        copy.keep(Some(&at_tempo(61)), start);
        assert_eq!(copy.wait(start), Some(COPY_DELAY));
        // More changes do not push it back.
        let later = start + Duration::from_secs(3);
        copy.keep(Some(&at_tempo(62)), later);
        assert_eq!(copy.wait(later), Some(Duration::from_secs(2)));
        assert!(!path.exists());
        copy.keep(Some(&at_tempo(63)), start + COPY_DELAY);
        assert_eq!(read(&path), Found::Pattern(at_tempo(63)));
        assert_eq!(copy.wait(start + COPY_DELAY), None);

        // What the copy holds already is no reason to write again.
        copy.keep(Some(&at_tempo(63)), later);
        assert_eq!(copy.wait(later), None);
        // Nor is a change that was taken back before its time.
        copy.keep(Some(&at_tempo(64)), later);
        copy.keep(Some(&at_tempo(63)), later);
        assert_eq!(copy.wait(later), None);

        // It goes at once when it is not needed.
        copy.keep(None, later);
        assert!(!path.exists());
        assert_eq!(copy.wait(later), None);
        Ok(())
    }

    #[test]
    fn a_write_that_fails_is_tried_again_until_it_works() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let mut copy = first_run(directory.path());
        // A folder is in the way of the file.
        std::fs::create_dir(&path)?;
        let start = Instant::now();
        copy.keep(Some(&at_tempo(61)), start);
        assert!(!copy.is_failing());
        let due = start + COPY_DELAY;
        copy.keep(Some(&at_tempo(61)), due);
        assert!(copy.is_failing());
        assert_eq!(copy.wait(due), Some(RETRY_DELAY));

        // Another change does not bring the next try closer.
        copy.keep(Some(&at_tempo(62)), due);
        assert_eq!(copy.wait(due), Some(RETRY_DELAY));
        std::fs::remove_dir(&path)?;
        copy.keep(Some(&at_tempo(62)), due + RETRY_DELAY);
        assert!(!copy.is_failing());
        assert_eq!(copy.wait(due), None);
        assert_eq!(read(&path), Found::Pattern(at_tempo(62)));
        Ok(())
    }

    #[test]
    fn a_copy_that_is_not_needed_any_more_is_not_failing() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut copy = first_run(directory.path());
        std::fs::create_dir(directory.path().join(FILE_NAME))?;
        copy.write_now(Some(&at_tempo(61)));
        assert!(copy.is_failing());
        copy.keep(None, Instant::now());
        assert!(!copy.is_failing());
        Ok(())
    }

    #[test]
    fn only_one_run_at_a_time_keeps_a_copy() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let lock = directory.path().join(LOCK_NAME);
        let mut first = first_run(directory.path());
        first.write_now(Some(&at_tempo(61)));
        // What the copy holds is not written again.
        std::fs::remove_file(&path)?;
        first.write_now(Some(&at_tempo(61)));
        assert!(!path.exists());
        write(&path, &at_tempo(61))?;

        let mut second = prepare(Some(path.clone()));
        assert_eq!(second.offer, None);
        assert_eq!(
            second.warning.as_deref(),
            Some(
                "Another Syzygy was open when this one started, so this one keeps no copy of unsaved changes"
            )
        );
        assert!(second.copy.owns(&path) && second.copy.owns(&lock));
        second.copy.write_now(Some(&at_tempo(62)));
        second.copy.write_now(None);
        assert_eq!(read(&path), Found::Pattern(at_tempo(61)));

        // The lock is free once the first is gone, and its file stays.
        assert!(first.owns(&path) && first.owns(&lock));
        assert!(first.owns(&directory.path().join("Recovery-Session.json")));
        assert!(!first.owns(&directory.path().join("groove.json")));
        assert!(!first.owns(Path::new(FILE_NAME)));
        let RecoveryCopy { _lock: held, .. } = &first;
        let _inherited = held.as_ref().ok_or("lock missing")?.inherited_handle()?;
        drop(first);
        assert!(lock.exists());
        let third = prepare(Some(path));
        assert_eq!((third.offer, third.warning), (Some(at_tempo(61)), None));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn undo_before_the_copy_delay_does_not_hide_a_replaced_copy() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let song = directory.path().join("song.json");
        let draft = at_tempo(121);
        let mut copy = first_run(directory.path());
        copy.write_now(Some(&draft));
        std::fs::rename(&path, &song)?;
        std::os::unix::fs::symlink(&song, &path)?;
        let now = Instant::now();
        copy.keep(Some(&at_tempo(155)), now);
        copy.keep(Some(&draft), now);
        assert!(copy.is_failing());
        assert_eq!(copy.wait(now), Some(RETRY_DELAY));
        std::fs::remove_file(&path)?;
        copy.keep(Some(&draft), now + RETRY_DELAY);
        assert_eq!(read(&path), Found::Pattern(draft));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn undo_can_still_use_an_unchanged_read_only_copy() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let mut copy = first_run(directory.path());
        let draft = at_tempo(121);
        copy.write_now(Some(&draft));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444))?;
        copy.write_now(Some(&at_tempo(155)));
        assert!(copy.is_failing());
        let now = Instant::now();
        copy.keep(Some(&draft), now);
        assert!(copy.can_offer(&draft));
        assert!(!copy.is_failing());
        assert_eq!(copy.wait(now), None);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn restricted_lock_permissions_still_protect_the_first_windows_draft()
    -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let lock = directory.path().join(LOCK_NAME);
        let mut first = first_run(directory.path());
        first.write_now(Some(&at_tempo(107)));
        let original = std::fs::read(&path)?;
        for mode in [0o444, 0o222, 0o000] {
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(mode))?;
            let second = prepare(Some(path.clone()));
            assert!(second.is_second);
            assert!(second.warning.is_some());
            assert!(second.offer.is_none());
            assert_eq!(std::fs::read(&path)?, original);
        }
        drop(first);
        std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o600))?;
        assert_eq!(prepare(Some(path)).offer, Some(at_tempo(107)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_released_lock_must_be_accessible_to_offer_the_draft() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let lock = directory.path().join(LOCK_NAME);
        let draft = at_tempo(107);
        first_run(directory.path()).write_now(Some(&draft));
        let original = std::fs::read(&path)?;

        for mode in [0o000, 0o200, 0o400, 0o600] {
            std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(mode))?;
            // A privileged process can still open a mode-000 file.
            let access = std::fs::File::open(&lock)
                .or_else(|_| std::fs::File::options().write(true).open(&lock));
            let mut run = prepare(Some(path.clone()));
            if let Err(error) = access {
                assert_eq!(mode, 0o000);
                assert_eq!(error.kind(), ErrorKind::PermissionDenied);
                assert!(run.is_second);
                assert!(run.offer.is_none());
                let warning = run.warning.ok_or("missing recovery warning")?;
                assert!(warning.contains("cannot access the recovery lock"));
                run.copy.write_now(Some(&at_tempo(130)));
                run.copy.write_now(None);
            } else {
                assert!(!run.is_second);
                assert_eq!(run.warning, None);
                assert_eq!(run.offer.as_ref(), Some(&draft));
                assert!(prepare(Some(path.clone())).is_second);
            }
            assert_eq!(std::fs::read(&path)?, original);
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_lock_keeps_the_first_runs_draft_private() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let lock = directory.path().join(LOCK_NAME);
        let target = directory.path().join("shared.lock");
        let mut first = first_run(directory.path());
        first.write_now(Some(&at_tempo(107)));
        std::fs::rename(&lock, &target)?;
        std::os::unix::fs::symlink(&target, &lock)?;
        let mut second = prepare(Some(path.clone()));
        assert!(second.is_second);
        assert!(second.offer.is_none());
        second.copy.write_now(None);
        assert_eq!(read(&path), Found::Pattern(at_tempo(107)));
        drop(first);

        // A link cannot stand in for the lock even once the first window
        // is gone. It might point to a song replaced during this session.
        for exists in [true, false] {
            if !exists {
                std::fs::remove_file(&target)?;
            }
            let blocked = prepare(Some(path.clone()));
            assert!(
                blocked
                    .warning
                    .as_deref()
                    .is_some_and(|text| text.contains("link"))
            );
            assert!(blocked.is_second);
            assert!(blocked.offer.is_none());
            assert_eq!(target.exists(), exists);
        }
        std::fs::remove_file(&lock)?;
        assert_eq!(prepare(Some(path)).offer, Some(at_tempo(107)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn an_unsearchable_folder_does_not_prove_the_lock_is_missing() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let folder = directory.path();
        let path = folder.join(FILE_NAME);
        let mut first = first_run(folder);
        first.write_now(Some(&at_tempo(107)));
        let original = folder.metadata()?.permissions();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o600))?;
        let second = prepare(Some(path.clone()));
        std::fs::set_permissions(folder, original)?;
        assert!(second.is_second);
        assert!(second.warning.is_some());
        assert!(second.offer.is_none());
        assert_eq!(read(&path), Found::Pattern(at_tempo(107)));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_lock_in_a_read_only_folder_does_not_hide_a_draft() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        write(&path, &at_tempo(107))?;
        let original = directory.path().metadata()?.permissions();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o500))?;
        let run = prepare(Some(path));
        std::fs::set_permissions(directory.path(), original)?;
        assert_eq!(run.offer, Some(at_tempo(107)));
        Ok(())
    }

    #[test]
    fn without_a_lock_the_copy_is_kept_all_the_same() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        std::fs::create_dir(directory.path().join(LOCK_NAME))?;
        let mut copy = first_run(directory.path());
        copy.write_now(Some(&at_tempo(61)));
        assert!(directory.path().join(FILE_NAME).exists());
        Ok(())
    }

    #[test]
    fn without_a_folder_there_is_no_copy() {
        let mut startup = prepare(None);
        assert_eq!((startup.offer, startup.warning), (None, None));
        assert!(!startup.copy.can_offer(&Model::default()));
        let now = Instant::now();
        startup.copy.keep(Some(&Model::default()), now);
        startup.copy.write_now(Some(&Model::default()));
        assert_eq!(startup.copy.wait(now), None);
        assert!(!startup.copy.owns(Path::new(FILE_NAME)));
    }
}
