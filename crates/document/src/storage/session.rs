//! The last editor session, kept locally between ordinary launches.
//!
//! A pattern file holds only playable cells. The session can also keep the
//! unfinished text for each cell. The editor rebuilds its own diagnostics.

use std::path::{Path, PathBuf};

use crate::files::{self, read_limited};
use crate::model::Model;
use serde::{Deserialize, Serialize};

use super::{
    FileDto, MAX_PATTERN_BYTES, StorageError, check_version, checked_pattern, pattern_file,
};

/// The name of the session in the app's own folder.
pub const FILE_NAME: &str = "last-session.json";
/// Version of the session envelope, independent of the embedded pattern.
const SESSION_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Session {
    #[serde(rename = "session_version")]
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
///
/// # Errors
///
/// When there is something at `path` that is not a session this version can read.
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
    check_version(session.pattern.version)?;
    let dir = super::sound_folder(path)?;
    let mut model = checked_pattern(&session.pattern, &dir)?;
    let file = session
        .file
        .filter(|file| file.is_absolute() && session.drafts.is_empty());
    for (index, text) in session.drafts {
        model.set_notation(index, &text);
    }
    Ok(Some(Snapshot { model, file }))
}

/// Whether Discard can keep this draft as Untitled. A writable folder
/// alone cannot guarantee that the contents fit or can be encoded.
#[must_use]
pub fn can_keep_draft(path: &Path, model: &Model) -> bool {
    files::can_be_written(path) && prepare(path, model, None).is_ok()
}

/// Keeps the final state in one atomic write. Discard passes no file name.
///
/// # Errors
///
/// When what is at `path` is not a session, or it cannot be written.
pub fn write(path: &Path, model: &Model, file: Option<&Path>) -> Result<(), StorageError> {
    let (dir, bytes) = prepare(path, model, file)?;
    std::fs::create_dir_all(dir)?;
    Ok(files::write_exact(path, &bytes)?)
}

fn prepare(
    path: &Path,
    model: &Model,
    file: Option<&Path>,
) -> Result<(PathBuf, Vec<u8>), StorageError> {
    // A user may have saved a pattern here and since opened another file,
    // or opened this one under a different name. Recheck before replacing it.
    read(path)?;
    let dir = super::sound_folder(path)?;
    let session = Session {
        version: SESSION_VERSION,
        pattern: pattern_file(model, &dir)?,
        file: file.map(Path::to_owned),
        drafts: model
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.notation_error.is_some())
            .map(|(index, row)| (index, row.notation.clone()))
            .collect(),
    };
    let bytes = super::encoded(serde_json::to_vec(&session))?;
    super::check_size(bytes.len())?;
    Ok((dir, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::row;
    use crate::storage::FIRST_VERSION;
    use std::error::Error;
    use syzygy_engine::Instrument;

    #[test]
    fn a_session_with_a_newer_instrument_comes_back() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        let mut model = Model::default();
        let row = model.rows.first_mut().ok_or("no row")?;
        row.set_instrument(Instrument::Cowbell);
        write(&path, &model, None)?;
        assert_eq!(read(&path)?.ok_or("no session")?.model, model);
        Ok(())
    }

    #[test]
    fn unfinished_text_comes_back_as_it_was_typed() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        let mut model = Model::default();
        model.set_notation(1, "Xx?");
        assert!(row(&model, 1)?.notation_error.is_some());
        write(&path, &model, None)?;
        let snapshot = read(&path)?.ok_or("no session")?;
        assert_eq!(snapshot.model, model);
        assert_eq!(row(&snapshot.model, 1)?.notation, "Xx?");
        Ok(())
    }

    /// Reopening the file would lose the text, and Save would then write over the file.
    #[test]
    fn a_file_is_only_reopened_when_it_is_whole_and_said_where() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        let file = directory.path().join("groove.json");
        let mut model = Model::default();
        let reopened = |model: &Model, file: &Path| -> Result<_, StorageError> {
            write(&path, model, Some(file))?;
            Ok(read(&path)?.and_then(|snapshot| snapshot.file))
        };
        assert_eq!(reopened(&model, &file)?, Some(file.clone()));
        // Nobody knows from which folder.
        assert_eq!(reopened(&model, Path::new("groove.json"))?, None);
        model.set_notation(1, "Xx?");
        assert_eq!(reopened(&model, &file)?, None);
        Ok(())
    }

    /// Saving would go through the link, into a file that is somebody else's.
    #[cfg(unix)]
    #[test]
    fn a_link_to_a_session_is_neither_read_nor_written_through() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let elsewhere = directory.path().join("elsewhere.json");
        write(&elsewhere, &Model::default(), None)?;
        let before = std::fs::read(&elsewhere)?;
        let path = directory.path().join("last-session.json");
        std::os::unix::fs::symlink(&elsewhere, &path)?;

        let mut other = Model::default();
        other.remove_row(0);
        for refused in [read(&path).err(), write(&path, &other, None).err()] {
            assert!(matches!(refused, Some(StorageError::Invalid(_))));
        }
        assert_eq!(std::fs::read(&elsewhere)?, before);
        Ok(())
    }

    #[test]
    fn a_session_of_a_newer_syzygy_is_refused_and_kept() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        write(&path, &Model::default(), None)?;
        let mut data: Session = serde_json::from_slice(&std::fs::read(&path)?)?;
        data.version = SESSION_VERSION + 1;
        let bytes = serde_json::to_vec(&data)?;
        std::fs::write(&path, &bytes)?;
        for refused in [
            read(&path).err(),
            write(&path, &Model::default(), None).err(),
        ] {
            assert!(matches!(
                refused,
                Some(StorageError::UnsupportedVersion(version)) if version == SESSION_VERSION + 1
            ));
        }
        assert_eq!(std::fs::read(&path)?, bytes);
        Ok(())
    }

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
        let mut data: Session = serde_json::from_slice(&std::fs::read(&path)?)?;
        data.pattern.version = 99;
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, serde_json::to_vec(&data)?);
        data.pattern.version = FIRST_VERSION;
        data.pattern.bpm = 0;
        std::fs::write(&path, serde_json::to_vec(&data)?)?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, serde_json::to_vec(&data)?);
        Ok(())
    }

    #[test]
    fn session_requires_its_own_version_and_preserves_unversioned_files()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last-session.json");
        write(&path, &crate::fixtures::four_tracks(), None)?;
        let mut data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)?;
        assert_eq!(
            data.get("session_version")
                .ok_or("missing session version")?,
            SESSION_VERSION
        );
        assert_eq!(
            data.pointer("/pattern/version")
                .ok_or("missing pattern version")?,
            FIRST_VERSION
        );
        data.as_object_mut()
            .ok_or("missing session")?
            .remove("session_version");
        let bytes = serde_json::to_vec(&data)?;
        std::fs::write(&path, &bytes)?;
        assert!(read(&path).is_err());
        assert!(write(&path, &Model::default(), None).is_err());
        assert_eq!(std::fs::read(&path)?, bytes);
        Ok(())
    }

    #[test]
    fn the_folder_of_a_session_is_made_if_it_is_not_there() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("Syzygy").join(FILE_NAME);
        write(&path, &Model::default(), None)?;
        assert_eq!(read(&path)?.ok_or("no session")?.model, Model::default());
        Ok(())
    }

    #[test]
    fn an_oversized_session_leaves_the_previous_one_intact() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(FILE_NAME);
        let model = Model::default();
        write(&path, &model, None)?;
        let bytes = std::fs::read(&path)?;
        let long = directory
            .path()
            .join("x".repeat(usize::try_from(MAX_PATTERN_BYTES)?));
        assert!(matches!(
            write(&path, &model, Some(&long)),
            Err(StorageError::Invalid(_))
        ));
        assert_eq!(std::fs::read(&path)?, bytes);
        Ok(())
    }
}
