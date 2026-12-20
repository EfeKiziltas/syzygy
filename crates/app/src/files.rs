//! Reading files the user (or a pattern file) points at, without trusting them.
//!
//! A path can name anything: a huge file, a device such as `/dev/zero` that
//! never ends, or a named pipe that blocks the reader forever. Reading such a
//! path with `std::fs::read` would freeze the window or eat all the memory, so
//! every read in the app goes through [`read_limited`].

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use thiserror::Error;

/// Why a file was not read.
#[derive(Debug, Error)]
pub enum ReadError {
    /// The path is a directory, a device, a pipe or similar, not a plain file.
    #[error("it is not a regular file")]
    NotAFile,
    /// The file is longer than the caller allows.
    #[error("it is too big ({size} bytes); the limit is {limit} bytes")]
    TooBig {
        /// The size of the file, in bytes (at least `limit + 1`).
        size: u64,
        /// The biggest size the caller accepts, in bytes.
        limit: u64,
    },
    /// The operating system refused: missing, no permission and so on.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// The last part of `path` as text that is safe to show in the window.
///
/// A file name can hold anything, including line breaks and the invisible
/// "right-to-left override" characters that make `kick\u{202e}vaw.exe` look
/// like another name. Those are shown as the replacement character instead.
#[must_use]
pub fn display_name(path: &Path) -> String {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    name.chars()
        .map(|character| {
            if character.is_control() || is_direction_control(character) {
                char::REPLACEMENT_CHARACTER
            } else {
                character
            }
        })
        .collect()
}

/// The characters that change the direction text is drawn in, which are not
/// "control" characters to Unicode but can still disguise a name.
const fn is_direction_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Reads a whole regular file of at most `limit` bytes.
///
/// The kind and size are checked *before* the file is opened (asking for the
/// metadata of a pipe does not block, opening it would), and again on the
/// handle that was opened, in case the path was pointed at something else in
/// between. The read itself stops one byte past the limit, so a file that
/// grows meanwhile cannot make it allocate more than `limit` bytes either.
///
/// # Errors
///
/// [`ReadError::NotAFile`] for anything but a regular file (symbolic links are
/// followed), [`ReadError::TooBig`] above `limit`, and [`ReadError::Io`] when
/// the system cannot open or read it.
pub fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, ReadError> {
    check(&fs::metadata(path)?, limit)?;
    let mut file = File::open(path)?;
    check(&file.metadata()?, limit)?;
    read_at_most(&mut file, limit)
}

/// Refuses anything that is not a regular file of at most `limit` bytes.
fn check(metadata: &fs::Metadata, limit: u64) -> Result<(), ReadError> {
    if !metadata.is_file() {
        return Err(ReadError::NotAFile);
    }
    if metadata.len() > limit {
        return Err(ReadError::TooBig {
            size: metadata.len(),
            limit,
        });
    }
    Ok(())
}

/// Reads `source` to its end, but gives up when it holds more than `limit` bytes.
///
/// It stops one byte past the limit, so a source that keeps growing cannot
/// make it allocate more than that.
fn read_at_most(source: &mut dyn Read, limit: u64) -> Result<Vec<u8>, ReadError> {
    let mut bytes = Vec::new();
    let mut limited = source.take(limit.saturating_add(1));
    limited.read_to_end(&mut bytes)?;
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if size > limit {
        return Err(ReadError::TooBig { size, limit });
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::process::Command;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn display_names_hide_line_breaks_and_direction_tricks() {
        assert_eq!(display_name(Path::new("/music/kick.wav")), "kick.wav");
        assert_eq!(display_name(Path::new("/music/a\nb.wav")), "a\u{fffd}b.wav");
        assert_eq!(
            display_name(Path::new("/music/kick\u{202e}vaw.exe")),
            "kick\u{fffd}vaw.exe"
        );
    }

    #[test]
    fn a_small_file_is_read_whole() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("small.bin");
        fs::write(&path, b"hello")?;
        assert_eq!(read_limited(&path, 5)?, b"hello");
        Ok(())
    }

    #[test]
    fn a_file_over_the_limit_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("big.bin");
        fs::write(&path, b"hello")?;
        let error = read_limited(&path, 4).err().ok_or("it was read")?;
        assert!(
            matches!(error, ReadError::TooBig { size: 5, limit: 4 }),
            "{error:?}"
        );
        Ok(())
    }

    /// The size is checked before the file is opened, but a file can grow in
    /// between: reading must stop at the limit anyway.
    #[test]
    fn a_source_that_grew_past_the_limit_is_refused_after_reading_one_byte_too_many() {
        let mut source = std::io::repeat(7);
        assert!(matches!(
            read_at_most(&mut source, 4),
            Err(ReadError::TooBig { size: 5, limit: 4 })
        ));
        assert!(matches!(read_at_most(&mut &b"abcd"[..], 4), Ok(bytes) if bytes == b"abcd"));
    }

    /// The handle that was opened is checked too, not only the path before it.
    #[test]
    fn the_opened_file_is_checked_as_well() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("big.bin");
        fs::write(&path, b"hello")?;
        let file = File::open(&path)?;
        assert!(matches!(
            check(&file.metadata()?, 4),
            Err(ReadError::TooBig { size: 5, limit: 4 })
        ));
        assert!(check(&file.metadata()?, 5).is_ok());
        let folder = File::open(directory.path())?;
        assert!(matches!(
            check(&folder.metadata()?, 100),
            Err(ReadError::NotAFile)
        ));
        Ok(())
    }

    #[test]
    fn a_directory_is_not_a_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        assert!(matches!(
            read_limited(directory.path(), 10),
            Err(ReadError::NotAFile)
        ));
        Ok(())
    }

    #[test]
    fn a_missing_file_is_an_io_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        assert!(matches!(
            read_limited(&directory.path().join("nope"), 10),
            Err(ReadError::Io(_))
        ));
        Ok(())
    }

    /// `/dev/zero` never ends: before the check it was read until memory ran out.
    #[test]
    fn an_endless_device_is_refused_without_reading_it() {
        assert!(matches!(
            read_limited(Path::new("/dev/zero"), 1024),
            Err(ReadError::NotAFile)
        ));
    }

    /// Opening a pipe nobody writes to blocks forever: before the check this hung.
    #[test]
    fn a_pipe_is_refused_instead_of_hanging() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pipe");
        let made = Command::new("mkfifo").arg(&path).status()?;
        assert!(made.success(), "mkfifo failed");
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            // A closed channel just means the test already gave up.
            let _ = sender.send(read_limited(&path, 1024));
        });
        // Generous: the refusal is instant; only the old hang needs the timeout.
        let result = receiver.recv_timeout(Duration::from_secs(10))?;
        assert!(matches!(result, Err(ReadError::NotAFile)));
        Ok(())
    }
}
