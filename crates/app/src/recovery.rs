//! A copy of the pattern for when the app is ended without asking.
//!
//! Quitting from the Dock menu, logging out and shutting down end the app
//! through the system, which does not let it ask about unsaved changes first
//! (see `README.md`). The app is told just before it ends, though, and then
//! writes the pattern here. The next launch offers to bring it back.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use syzygy::model::Model;

use crate::storage::{self, StorageError};

/// Where the copy lives, given the user's home folder and `XDG_DATA_HOME`.
///
/// On macOS that is `~/Library/Application Support/Syzygy/recovery.json`,
/// elsewhere `$XDG_DATA_HOME/syzygy/recovery.json` or
/// `~/.local/share/syzygy/recovery.json`. `None` when there is no home
/// folder to put it in.
pub fn path(
    home: Option<OsString>,
    xdg_data_home: Option<OsString>,
    macos: bool,
) -> Option<PathBuf> {
    let home = home.filter(|home| !home.is_empty()).map(PathBuf::from)?;
    let folder = if macos {
        home.join("Library/Application Support/Syzygy")
    } else {
        xdg_data_home
            .filter(|folder| !folder.is_empty())
            .map_or_else(|| home.join(".local/share"), PathBuf::from)
            .join("syzygy")
    };
    Some(folder.join("recovery.json"))
}

/// Where a copy that cannot be read is moved to, next to the copy at `path`.
pub fn kept_path(path: &Path) -> PathBuf {
    path.with_file_name("recovery-kept.json")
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
    /// A copy that cannot be read, now moved to [`kept_path`].
    Kept,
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
    pub warning: Option<&'static str>,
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
                     this session keeps no copy",
                )
            } else {
                Some(
                    "A recovery copy that this version cannot read was left in place; \
                     this session keeps its own copy as recovery-session.json",
                )
            }
        }
        Found::Kept => {
            Some("A recovery copy that this version cannot read was kept as recovery-kept.json")
        }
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

/// What is kept at `path`. A file whose content is not a pattern is of no use
/// to anyone, so it is removed. A file that could not be read, or that a newer
/// version of the app wrote, is moved to [`kept_path`], replacing an older one,
/// so that the copy of this session cannot overwrite it. If it cannot be moved
/// it stays where it is, and the caller must not write or remove it.
pub fn read(path: &Path) -> Found {
    if !path.exists() {
        return Found::Nothing;
    }
    match storage::load(path) {
        Ok(model) => Found::Pattern(model),
        Err(StorageError::Json(_) | StorageError::Invalid(_) | StorageError::NotText) => {
            remove(path);
            Found::Nothing
        }
        Err(_) => {
            if std::fs::rename(path, kept_path(path)).is_ok() {
                Found::Kept
            } else {
                Found::Blocked
            }
        }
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

    /// A folder name as the environment gives it.
    fn os(text: &str) -> OsString {
        text.into()
    }

    #[test]
    fn the_copy_lives_in_the_application_support_folder_on_a_mac() {
        assert_eq!(
            path(Some(os("/Users/ada")), Some(os("/ignored")), true),
            Some(PathBuf::from(
                "/Users/ada/Library/Application Support/Syzygy/recovery.json"
            ))
        );
    }

    #[test]
    fn elsewhere_it_follows_the_xdg_data_folder_or_falls_back_to_the_home_folder() {
        assert_eq!(
            path(Some(os("/home/ada")), Some(os("/data")), false),
            Some(PathBuf::from("/data/syzygy/recovery.json"))
        );
        assert_eq!(
            path(Some(os("/home/ada")), Some(os("")), false),
            Some(PathBuf::from("/home/ada/.local/share/syzygy/recovery.json"))
        );
        assert_eq!(
            path(Some(os("/home/ada")), None, false),
            Some(PathBuf::from("/home/ada/.local/share/syzygy/recovery.json"))
        );
    }

    #[test]
    fn without_a_home_folder_there_is_no_place() {
        assert_eq!(path(None, Some(os("/data")), true), None);
        assert_eq!(path(Some(os("")), None, false), None);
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
    fn a_copy_that_is_not_a_pattern_is_removed_instead_of_offered() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        std::fs::write(&path, "not a pattern")?;
        assert_eq!(read(&path), Found::Nothing);
        assert!(!path.exists());
        assert!(!kept_path(&path).exists());
        Ok(())
    }

    #[test]
    fn a_copy_from_a_newer_version_is_not_offered_but_is_moved_aside() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        let kept = directory.path().join("recovery-kept.json");
        // An older kept copy is replaced.
        std::fs::write(&kept, "older")?;
        std::fs::write(&path, r#"{ "version": 99 }"#)?;
        assert_eq!(read(&path), Found::Kept);
        assert!(!path.exists());
        assert_eq!(std::fs::read_to_string(&kept)?, r#"{ "version": 99 }"#);
        Ok(())
    }

    #[test]
    fn a_copy_that_cannot_be_moved_aside_stays_where_it_is() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        // A folder is in the way.
        std::fs::create_dir(kept_path(&path))?;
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
        assert_eq!(read_or_adopt(&path), Found::Kept);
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
