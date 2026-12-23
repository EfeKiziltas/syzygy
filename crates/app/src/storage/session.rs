//! The last editor session, kept locally between ordinary launches.
//!
//! A pattern file holds only playable cells. The session can also keep the
//! unfinished text for each cell. The editor rebuilds its own diagnostics.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use syzygy::files::{read_limited, write_atomically};
use syzygy::model::Model;

use super::{
    FORMAT_VERSION, FileDto, MAX_PATTERN_BYTES, StorageError, checked_pattern, pattern_file,
};

/// Version of the session envelope, independent of the embedded pattern.
const SESSION_VERSION: u32 = 1;

/// The first snapshots had no session version. They use the version 1 layout.
fn first_session_version() -> u32 {
    1
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    #[serde(rename = "session_version", default = "first_session_version")]
    version: u32,
    pattern: FileDto,
    /// Only a clean, saved pattern has a destination for Save.
    file: Option<PathBuf>,
    /// Track index and text, only for rows whose text differs from the playable cell.
    drafts: Vec<(usize, String)>,
}

/// The editor contents and the saved file to reopen, if there was one.
pub struct Snapshot {
    /// The exact draft, or a fallback if the saved file is unavailable.
    pub model: Model,
    /// Only a saved pattern can have a file name.
    pub file: Option<PathBuf>,
}

/// Read and validate the local copy without opening the file it refers to.
/// A missing copy is normal on first launch. Anything else that cannot be
/// read must be left in place and reported on startup.
pub fn read(path: &Path) -> Result<Option<Snapshot>, StorageError> {
    // Regular pattern saves follow symlinks. Session writes must never do so.
    if path.is_symlink() {
        return Err(StorageError::Invalid(
            "session path is a symbolic link".into(),
        ));
    }
    if !path.try_exists()? {
        return Ok(None);
    }
    let bytes = read_limited(path, MAX_PATTERN_BYTES).map_err(StorageError::Unreadable)?;
    let session: Session = serde_json::from_slice(&bytes)?;
    if session.version != SESSION_VERSION {
        return Err(StorageError::UnsupportedVersion(session.version));
    }
    if session.pattern.version != FORMAT_VERSION {
        return Err(StorageError::UnsupportedVersion(session.pattern.version));
    }
    let dir = path.parent().unwrap_or(Path::new(""));
    let mut model = checked_pattern(&session.pattern, dir)?;
    let file = session
        .file
        .filter(|file| file.is_absolute() && session.drafts.is_empty());
    for (index, text) in session.drafts {
        model.set_notation(index, &text);
    }
    Ok(Some(Snapshot { model, file }))
}

/// Keeps the final state in one atomic write. Discard passes no file name.
pub fn write(path: &Path, model: &Model, file: Option<&Path>) -> Result<(), StorageError> {
    // A user may have saved a pattern here and since opened another file,
    // or opened this one under a different name. Recheck before replacing it.
    read(path)?;
    let dir = path.parent().unwrap_or(Path::new(""));
    let session = Session {
        version: SESSION_VERSION,
        pattern: pattern_file(model, dir)?,
        file: file.map(Path::to_owned),
        drafts: model
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.notation_error.is_some())
            .map(|(index, row)| (index, row.notation.clone()))
            .collect(),
    };
    std::fs::create_dir_all(dir)?;
    Ok(write_atomically(path, &serde_json::to_vec(&session)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    #[test]
    fn session_ignores_corrupt_or_newer_data() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        std::fs::write(&path, "broken")?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "broken");
        std::fs::remove_file(&path)?;
        write(&path, &Model::default(), None)?;
        let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        data["pattern"]["version"] = 99.into();
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, serde_json::to_vec(&data)?);
        data["pattern"]["version"] = FORMAT_VERSION.into();
        data["pattern"]["bpm"] = 0.into();
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, serde_json::to_vec(&data)?);
        Ok(())
    }

    #[test]
    fn session_reads_unversioned_drafts_and_versions_them_on_the_next_write()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        let mut model = Model::default();
        model.set_notation(0, "Xx?");
        write(&path, &model, None)?;
        let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        data.as_object_mut()
            .ok_or("missing session")?
            .remove("session_version");
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        let old = read(&path)?.ok_or("missing draft")?;
        assert_eq!(old.model, model);
        assert!(old.file.is_none());
        write(&path, &old.model, None)?;
        let updated: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(updated["session_version"], SESSION_VERSION);
        assert_eq!(updated["pattern"]["version"], FORMAT_VERSION);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn session_write_leaves_links_to_user_files_alone() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        let file = directory.path().join("practice.json");
        std::fs::write(&file, "original")?;
        std::os::unix::fs::symlink(&file, &path)?;
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read_to_string(&file)?, "original");
        Ok(())
    }
}
