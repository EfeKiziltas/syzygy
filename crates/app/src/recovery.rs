//! A copy of the pattern for when the app is ended without asking.
//!
//! Quitting from the Dock menu, logging out and shutting down end the app
//! through the system, which does not let it ask about unsaved changes first
//! (see `README.md`). The app is told just before it ends, though, and then
//! writes the pattern here. The next launch offers to bring it back.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use syzygy::model::Model;

use crate::storage::{self, StorageError};

/// The name of the copy in the app's own folder.
pub const FILE_NAME: &str = "recovery.json";

/// How many copies that cannot be read are kept. With more than that something
/// else is wrong, and the next one stays where it is.
const MAX_KEPT: u32 = 99;

/// What the copy with this number that cannot be read is called, next to the one
/// that is offered.
fn kept_name(number: u32) -> String {
    match number {
        1 => "recovery-kept.json".to_owned(),
        _ => format!("recovery-kept-{number}.json"),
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
#[cfg(test)]
pub fn take_all_names(path: &Path) -> std::io::Result<()> {
    (1..=MAX_KEPT).try_for_each(|number| std::fs::write(path.with_file_name(kept_name(number)), ""))
}

/// Where a session keeps its own copy, next to a copy at `path` that is [`Found::Blocked`].
fn fallback_path(path: &Path) -> PathBuf {
    path.with_file_name("recovery-session.json")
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
    /// A copy that cannot be read and could not be moved, so it is still there.
    Blocked,
}

/// The recovery offer and the location this run can safely use, even if
/// an unreadable copy had to stay where it was.
pub struct Startup {
    /// The file this run may remove or write.
    pub path: Option<PathBuf>,
    /// A pattern that still needs a Restore or Discard decision.
    pub offer: Option<Model>,
    /// Why the ordinary recovery location was unavailable.
    pub warning: Option<String>,
}

/// Resolve the primary and fallback copies before the window opens.
pub fn prepare(mut path: Option<PathBuf>) -> Startup {
    let mut found = path.as_deref().map_or(Found::Nothing, read_or_adopt);
    let warning = match found {
        Found::Blocked => {
            path = path.as_deref().map(fallback_path);
            found = path.as_deref().map_or(Found::Nothing, read);
            if found == Found::Blocked {
                path = None;
                Some(
                    "Recovery copies that this version cannot read were left in place; \
                     this session keeps no copy"
                        .to_owned(),
                )
            } else {
                Some(
                    "A recovery copy that this version cannot read was left in place; \
                     this session keeps its own copy as recovery-session.json"
                        .to_owned(),
                )
            }
        }
        Found::Kept(ref name) => Some(format!(
            "A recovery copy that this version cannot read was kept as {name}"
        )),
        Found::Nothing | Found::Pattern(_) => None,
    };
    let offer = match found {
        Found::Pattern(model) => Some(model),
        _ => None,
    };
    Startup {
        path,
        offer,
        warning,
    }
}

/// Writes `model` to `path`, making its folder first.
///
/// # Errors
///
/// The error of [`storage::save`], or [`StorageError::Io`] when the folder
/// cannot be made.
pub fn write(path: &Path, model: &Model) -> Result<(), StorageError> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    storage::save(path, model)
}

/// What is kept at `path`. A file that this version cannot read may still hold
/// the only copy of someone's work: a newer version may have written it, with an
/// instrument or a setting that this one does not know. It is moved to a name of
/// its own, so that neither the copy of this session nor a later one can overwrite
/// it. If it cannot be moved it stays where it is, and the caller must not write
/// or remove it.
pub fn read(path: &Path) -> Found {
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
pub fn read_or_adopt(path: &Path) -> Found {
    match read(path) {
        Found::Nothing if std::fs::rename(fallback_path(path), path).is_ok() => read(path),
        found => found,
    }
}

/// Removes the copy at `path`, if any.
pub fn remove(path: &Path) {
    // Nothing to do if it is already gone or cannot be removed: it is only offered again.
    let _ = std::fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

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
}
