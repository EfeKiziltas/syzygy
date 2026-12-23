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

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    pattern: FileDto,
    /// Only a clean, saved pattern has a destination for Save.
    file: Option<PathBuf>,
    /// Track index and text, only for rows whose text differs from the playable cell.
    drafts: Vec<(usize, String)>,
}

/// Recognize a session without opening the pattern it refers to.
fn read_snapshot(path: &Path) -> Result<Session, StorageError> {
    let bytes = read_limited(path, MAX_PATTERN_BYTES).map_err(StorageError::Unreadable)?;
    let session: Session = serde_json::from_slice(&bytes)?;
    if session.pattern.version != FORMAT_VERSION {
        return Err(StorageError::UnsupportedVersion(session.pattern.version));
    }
    Ok(session)
}

/// Keeps the final state in one atomic write. Discard passes no file name.
pub fn write(path: &Path, model: &Model, file: Option<&Path>) -> Result<(), StorageError> {
    // Regular pattern saves follow symlinks. An automatic write must never
    // follow a link from the session location into a user's pattern.
    if path.is_symlink() {
        return Err(StorageError::Invalid(
            "session path is a symbolic link".into(),
        ));
    }
    // A user may have saved a pattern here and since opened another file,
    // or opened this one under a different name. Only replace a known session.
    if path.try_exists()? {
        read_snapshot(path)?;
    }
    let dir = path.parent().unwrap_or(Path::new(""));
    let session = Session {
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

/// A missing or unreadable session leaves the starter pattern in place.
/// If the original file went away or changed, keep the work as Untitled so
/// that the next Save cannot overwrite someone else's changes.
pub fn read(path: &Path) -> Option<(Model, Option<PathBuf>)> {
    let session = read_snapshot(path).ok()?;
    let mut model = checked_pattern(&session.pattern, path.parent()?).ok()?;
    for (index, text) in session.drafts {
        model.set_notation(index, &text);
    }
    let file = session
        .file
        .filter(|file| file.is_absolute() && super::load(file).is_ok_and(|saved| saved == model));
    Some((model, file))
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
        assert!(read(&path).is_none());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "broken");
        std::fs::remove_file(&path)?;
        write(&path, &Model::default(), None)?;
        let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        data["pattern"]["version"] = 99.into();
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_none());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, serde_json::to_vec(&data)?);
        data["pattern"]["version"] = FORMAT_VERSION.into();
        data["pattern"]["bpm"] = 0.into();
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_none());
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
