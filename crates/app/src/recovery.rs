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

/// The pattern kept at `path`, if there is one. A file whose content is not a
/// pattern is of no use to anyone, so it is removed. A file that could not be
/// read, or that a newer version of the app wrote, is kept for a later try.
pub fn read(path: &Path) -> Option<Model> {
    if !path.exists() {
        return None;
    }
    storage::load(path)
        .inspect_err(|error| {
            if matches!(
                error,
                StorageError::Json(_) | StorageError::Invalid(_) | StorageError::NotText
            ) {
                remove(path);
            }
        })
        .ok()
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
        let mut model = Model::default();
        model.set_notation(0, "Xx.x");
        write(&path, &model)?;
        assert_eq!(read(&path), Some(model));
        remove(&path);
        assert!(!path.exists());
        assert_eq!(read(&path), None);
        Ok(())
    }

    #[test]
    fn a_copy_that_is_not_a_pattern_is_removed_instead_of_offered() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        std::fs::write(&path, "not a pattern")?;
        assert_eq!(read(&path), None);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn a_copy_from_a_newer_version_is_not_offered_but_is_kept() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("recovery.json");
        std::fs::write(&path, r#"{ "version": 99 }"#)?;
        assert_eq!(read(&path), None);
        assert!(path.exists());
        Ok(())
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
