//! Reading and writing the files the user (or a pattern file) points at.
//!
//! `write_atomically` and [`write_atomically_with`] write to a temporary file
//! and replace the destination in a single rename.
//!
//! A path can name anything: a huge file, a device such as `/dev/zero` that
//! never ends, or a named pipe that blocks the reader forever. Reading such a
//! path with `std::fs::read` would freeze the window or eat all the memory, so
//! every read in the app goes through `read_limited`.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};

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

/// The name of the file at `path` without its extension, made safe to show in
/// the same way as [`display_name`]. A path with no file name is shown whole.
#[must_use]
pub fn display_stem(path: &Path) -> String {
    path.file_stem()
        .map_or_else(|| display_name(path), |stem| display_name(Path::new(stem)))
}

/// The last part of `path` as text that is [safe to show](safe_to_show) in the
/// window.
#[must_use]
pub fn display_name(path: &Path) -> String {
    safe_to_show(&path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    ))
}

/// `text` from outside, such as a file name, as one line that shows what is in it.
///
/// It can hold anything, including line breaks and the invisible "right-to-left
/// override" characters that make `kick\u{202e}vaw.exe` look like another name.
/// Those are shown as the replacement character instead.
#[must_use]
pub fn safe_to_show(text: &str) -> String {
    text.chars()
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
pub(crate) const fn is_direction_control(character: char) -> bool {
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
pub(crate) fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, ReadError> {
    check(&fs::metadata(path)?, limit)?;
    let mut file = File::open(path)?;
    check(&file.metadata()?, limit)?;
    read_at_most(&mut file, limit)
}

/// The file that `path` stands for: the target when `path` is a symbolic link,
/// else `path` as it is.
///
/// Ordinary paths are not rewritten, so links in the folders above stay as
/// the user wrote them.
///
/// # Errors
///
/// When `path` is a link whose target cannot be found.
pub(crate) fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
        return Ok(path.to_owned());
    }
    fs::canonicalize(path).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("the link points to a file that cannot be found: {error}"),
        )
    })
}

/// Compare write destinations, including a new file beneath a linked folder.
/// The final component might not exist yet, so resolve its parent separately.
pub(crate) fn destination(path: &Path) -> PathBuf {
    // A managed link can still be dangling. Creating its target would
    // let the next automatic write replace the user's new file. Follow
    // the names without requiring the last one to exist, bounding loops.
    let mut target = path.to_owned();
    for _ in 0..40 {
        let Ok(next) = fs::read_link(&target) else {
            break;
        };
        target.pop();
        target.push(next);
    }
    if let Some(name) = target.file_name()
        && let Some(parent) = target.parent()
        && let Ok(folder) = fs::canonicalize(if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        })
    {
        return folder.join(name);
    }
    target
}

/// macOS volumes commonly treat different capitalisations as one name.
pub(crate) fn same_destination(left: &Path, right: &Path) -> bool {
    left.parent() == right.parent()
        && left
            .file_name()
            .zip(right.file_name())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// An exclusive lock. A process started by another thread can briefly
/// share the handle, so closing our own copy need not release the lock.
#[derive(Debug)]
pub(crate) struct FileLock(File);

impl FileLock {
    /// Recovery, the kit and instrument lists must honour existing locks
    /// even if only the owner can write the empty file.
    pub(crate) fn open(name: &Path) -> Result<Self, fs::TryLockError> {
        // A linked neighbour could point at a song. Replacing that song
        // would let another writer lock a different file under the same name.
        File::create_new(name)
            .or_else(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists
                    && name.symlink_metadata()?.is_file()
                {
                    // A shared folder can have a read-only lock neighbour.
                    // Some file systems need write access for an exclusive lock.
                    let handle = File::options().write(true).open(name);
                    if matches!(&handle, Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
                    {
                        File::open(name)
                    } else {
                        handle
                    }
                } else {
                    Err(error)
                }
            })
            .map_err(fs::TryLockError::Error)
            .and_then(FileLock::acquire)
    }

    fn acquire(file: File) -> Result<Self, fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }

    #[cfg(test)]
    pub(crate) fn inherited_handle(&self) -> std::io::Result<File> {
        self.0.try_clone()
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Hold the kit or instrument list's lock from the last read through the rename.
/// Locking the original would leave the replacement unprotected. Keep the
/// empty neighbour so every writer sees the same lock.
pub(crate) fn lock_changes(path: &Path) -> std::io::Result<FileLock> {
    let name = lock_path(&real_path(path)?);
    FileLock::open(&name).map_err(|error| lock_error(&name, error))
}

/// Use the same hidden neighbour on every platform, including shared folders.
/// Names that would exceed 255 bytes share one short lock in that directory.
pub(crate) fn lock_path(path: &Path) -> PathBuf {
    let Some(file) = path.file_name() else {
        return path.to_owned();
    };
    let mut name = OsString::from(".");
    name.push(file);
    name.push(".lock");
    if name.len() > 255 {
        return path.with_file_name(".syzygy-long-name.lock");
    }
    path.with_file_name(name)
}

fn lock_error(name: &Path, error: fs::TryLockError) -> std::io::Error {
    match error {
        fs::TryLockError::WouldBlock => std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "another window is saving changes. Try again in a moment",
        ),
        fs::TryLockError::Error(error) => std::io::Error::new(
            error.kind(),
            format!("could not lock {}: {error}", display_name(name)),
        ),
    }
}

/// Check the destination before both Quit and the write. Only a user-chosen
/// name may follow a link, and the caller must already have resolved it.
fn temporary_path(path: &Path) -> std::io::Result<PathBuf> {
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the path has no file name",
        )
    })?;
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.is_symlink() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the destination is a symbolic link",
            ));
        }
        if metadata.is_dir() {
            return Err(std::io::ErrorKind::IsADirectory.into());
        }
        if metadata.permissions().readonly() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the file is read-only",
            ));
        }
    }
    Ok(path.with_file_name(temporary_name(name)))
}

/// Writes `bytes` to the file at `path`, replacing it if it exists.
///
/// We write and flush a temporary file in the same folder and ask the disk
/// to sync it before renaming it over `path`. We tolerate some sync errors
/// and do not sync the folder after the rename, so even a successful save
/// may be lost in a power cut.
///
/// On error the original stays in place. We try to remove the temporary file
/// and report the save error even if removal fails. An interruption before
/// the rename can also leave the temporary file behind.
///
/// A file that is replaced keeps its permissions, and a symbolic link stays a
/// link: the file it points to is the one replaced. A link to a file that
/// cannot be found is left alone, and nothing is written.
///
/// # Errors
///
/// The error of the system when the temporary file cannot be written or moved,
/// the error of `real_path`, `PermissionDenied` when the file at `path` is
/// read-only, or `InvalidInput` when `path` has no file name.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomically_with(path, |writer| writer.write_all(bytes))
}

/// Like `write_atomically`, for contents that are made as they are written.
///
/// `write` gets a buffered writer on the temporary file and writes the whole
/// of the new contents to it, a little at a time, so a long file never has to
/// be in memory. When it returns `Ok`, the buffer is flushed and the disk
/// is asked to sync before the file is moved over `path`. A timeout or a
/// reported write failure stops the save. Drives that cannot sync are allowed.
/// On error the original stays in place and we try to remove the temporary file.
/// Permissions and symbolic links are kept as in `write_atomically`.
///
/// # Errors
///
/// Returns errors from `write` and `real_path`, a sync failure as above or
/// the system error if the temporary file cannot be made, flushed or moved.
/// A read-only file gives `PermissionDenied` and a path with no file name
/// gives `InvalidInput`.
pub fn write_atomically_with(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
) -> std::io::Result<()> {
    write_and_sync(&real_path(path)?, write, File::sync_all)
}

/// Write to this exact name, without following a link to another file.
/// Use for automatic copies and for destinations already resolved by Save.
pub(crate) fn write_exact(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_and_sync(path, |writer| writer.write_all(bytes), File::sync_all)
}

fn write_and_sync(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> std::io::Result<()>,
    sync: impl FnOnce(&File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let temporary = temporary_path(path)?;
    // Only clean up a file we created, even if a stale name collides.
    let mut writer = BufWriter::new(File::create_new(&temporary)?);
    let synced = write(&mut writer).and_then(|()| {
        writer.flush()?;
        // Or a power cut soon after the move could leave an empty file.
        forgive_no_sync(sync(writer.get_ref()))
    });
    drop(writer);
    let written = synced
        .and_then(|()| copy_permissions(path, &temporary))
        .and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        // Nothing to do if even the clean-up fails; the original error is the one to report.
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Keep known write failures and timeouts. Some network drives have no sync
/// operation and each may report that with a different error.
fn forgive_no_sync(synced: std::io::Result<()>) -> std::io::Result<()> {
    /// `EIO`, which has no [`ErrorKind`](std::io::ErrorKind).
    const INPUT_OUTPUT_ERROR: i32 = 5;
    synced.or_else(|error| {
        let lost = matches!(
            error.kind(),
            std::io::ErrorKind::StorageFull
                | std::io::ErrorKind::QuotaExceeded
                | std::io::ErrorKind::TimedOut
        ) || error.raw_os_error() == Some(INPUT_OUTPUT_ERROR);
        if lost { Err(error) } else { Ok(()) }
    })
}

/// Check the destination and try the temporary file without replacing anything.
#[must_use]
pub(crate) fn can_be_written(path: &Path) -> bool {
    let Ok(probe) = temporary_path(path) else {
        return false;
    };
    fs::create_dir_all(path.parent().unwrap_or(Path::new("")))
        .and_then(|()| File::create_new(&probe))
        .and_then(|_| fs::remove_file(&probe))
        .is_ok()
}

/// A name for the temporary file of a file called `name`. It is short, since a
/// name can be as long as the disk allows, and never the same twice: another
/// window may be writing the same file at this moment.
fn temporary_name(name: &OsStr) -> String {
    static WRITTEN: AtomicU64 = AtomicU64::new(0);
    let number = WRITTEN.fetch_add(1, Ordering::Relaxed);
    let mut hasher = DefaultHasher::new();
    (name, process::id(), number).hash(&mut hasher);
    format!(".{:016x}.syzygy-tmp", hasher.finish())
}

/// Gives `to` the permissions of the file at `from`, if there is one.
fn copy_permissions(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Ok(metadata) = fs::metadata(from) {
        fs::set_permissions(to, metadata.permissions())?;
    }
    Ok(())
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

    /// The names of everything in `directory`.
    fn names(directory: &Path) -> Result<Vec<std::ffi::OsString>, Box<dyn Error>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(directory)? {
            names.push(entry?.file_name());
        }
        Ok(names)
    }

    #[test]
    fn a_new_relative_name_has_the_current_folder_as_destination() -> Result<(), Box<dyn Error>> {
        let here = std::env::current_dir()?.canonicalize()?;
        assert_eq!(
            destination(Path::new("new-song.json")),
            here.join("new-song.json")
        );
        assert_eq!(destination(Path::new("/")), Path::new("/"));
        Ok(())
    }

    #[test]
    fn a_hidden_lock_counts_both_the_dot_and_suffix_towards_the_limit() {
        let folder = Path::new("folder");
        let fits = "a".repeat(249);
        assert_eq!(
            lock_path(&folder.join(&fits)),
            folder.join(format!(".{fits}.lock"))
        );
        assert_eq!(
            lock_path(&folder.join("a".repeat(250))),
            folder.join(".syzygy-long-name.lock")
        );
        assert_eq!(lock_path(Path::new(".")), Path::new("."));
    }

    #[cfg(unix)]
    #[test]
    fn hidden_locks_preserve_the_exact_name() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new(OsStr::from_bytes(b"folder/.beat-\xff.json"));
        let lock = OsStr::from_bytes(b"folder/..beat-\xff.json.lock");
        assert_eq!(lock_path(path), Path::new(lock));
    }

    #[test]
    fn a_lock_error_is_preserved_when_the_file_system_does_not_support_locking() {
        let error = std::io::Error::from(std::io::ErrorKind::Unsupported);
        assert_eq!(
            lock_error(Path::new(".kit.json.lock"), fs::TryLockError::Error(error)).kind(),
            std::io::ErrorKind::Unsupported
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_link_and_its_target_share_one_lock_even_after_a_rename() -> Result<(), Box<dyn Error>> {
        let folder = tempfile::tempdir()?;
        let target = folder.path().join("kit.json");
        let link = folder.path().join("link.json");
        fs::write(&target, b"before")?;
        std::os::unix::fs::symlink(&target, &link)?;
        let guard = lock_changes(&link)?;
        assert!(folder.path().join(".kit.json.lock").is_file());
        assert!(!folder.path().join(".link.json.lock").exists());
        write_atomically(&target, b"after")?;
        let busy = lock_changes(&target).err().ok_or("lost the lock")?;
        assert_eq!(busy.kind(), std::io::ErrorKind::WouldBlock);
        assert!(busy.to_string().contains("Try again"));
        // A child process starting on another thread can still have this handle.
        let _inherited = guard.inherited_handle()?;
        drop(guard);
        let _guard = lock_changes(&target)?;
        assert_eq!(fs::read(&link)?, b"after");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_kit_lock_still_excludes_writers() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let kit = dir.path().join("kit.json");
        let lock = dir.path().join(".kit.json.lock");
        fs::write(&lock, b"")?;
        fs::set_permissions(&lock, fs::Permissions::from_mode(0o444))?;
        let other = File::open(&lock)?;
        other.try_lock()?;
        let busy = lock_changes(&kit).err().ok_or("lost the lock")?;
        assert_eq!(busy.kind(), std::io::ErrorKind::WouldBlock);
        other.unlock()?;
        let _guard = lock_changes(&kit)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_cannot_create_a_file_through_an_existing_link() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir()?;
        let kit = dir.path().join("kit.json");
        let target = dir.path().join("settings.json");
        std::os::unix::fs::symlink(&target, dir.path().join(".kit.json.lock"))?;
        assert!(lock_changes(&kit).is_err());
        assert!(!target.exists());
        fs::write(&target, b"saved")?;
        assert!(lock_changes(&kit).is_err());
        assert_eq!(fs::read(&target)?, b"saved");
        Ok(())
    }

    #[test]
    fn writing_replaces_the_old_file_and_leaves_no_temporary_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        fs::write(&path, b"old")?;
        write_atomically(&path, b"new")?;
        assert_eq!(fs::read(&path)?, b"new");
        assert_eq!(
            names(directory.path())?,
            [std::ffi::OsString::from("out.bin")]
        );
        Ok(())
    }

    #[test]
    fn two_that_write_the_same_file_at_once_do_not_mix() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        let result = write_atomically_with(&path, |writer| {
            writer.write_all(b"first")?;
            writer.flush()?;
            // Another window writes it from start to end meanwhile.
            write_atomically(&path, b"the second")?;
            assert_eq!(fs::read(&path)?, b"the second");
            writer.write_all(b" one")
        });
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fs::read(&path)?, b"first one");
        assert_eq!(names(directory.path())?, ["out.bin"]);
        Ok(())
    }

    #[test]
    fn whether_a_file_can_be_written_is_found_out_without_a_trace() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("not there yet");
        assert!(can_be_written(&folder.join("out.bin")));
        assert_eq!(names(&folder)?, Vec::<std::ffi::OsString>::new());
        fs::write(directory.path().join("file"), "")?;
        assert!(!can_be_written(&directory.path().join("file/out.bin")));
        Ok(())
    }

    #[test]
    fn a_write_that_fails_leaves_neither_the_target_nor_a_temporary_file()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // The folder is not there, so the temporary file cannot be made.
        let missing = directory.path().join("no").join("out.bin");
        assert!(write_atomically(&missing, b"new").is_err());
        assert_eq!(names(directory.path())?, Vec::<std::ffi::OsString>::new());
        // A folder cannot be replaced by a file.
        let target = directory.path().join("folder");
        fs::create_dir(&target)?;
        assert!(!can_be_written(&target));
        assert_eq!(
            write_atomically(&target, b"new")
                .err()
                .map(|error| error.kind()),
            Some(std::io::ErrorKind::IsADirectory)
        );
        assert!(target.is_dir());
        assert_eq!(
            names(directory.path())?,
            [std::ffi::OsString::from("folder")]
        );
        // A path with no file name has nowhere to go.
        let error = write_atomically(Path::new("/"), b"new")
            .err()
            .ok_or("it was written")?;
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        Ok(())
    }

    #[test]
    fn contents_written_piece_by_piece_replace_the_file_whole() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        fs::write(&path, b"old")?;
        let result = write_atomically_with(&path, |writer| {
            writer.write_all(b"ne")?;
            writer.write_all(b"w")
        });
        assert!(result.is_ok());
        assert_eq!(fs::read(&path)?, b"new");
        assert_eq!(
            names(directory.path())?,
            [std::ffi::OsString::from("out.bin")]
        );
        Ok(())
    }

    #[test]
    fn a_writer_that_gives_up_leaves_the_old_file_and_no_temporary_one()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        fs::write(&path, b"old")?;
        let result = write_atomically_with(&path, |writer| {
            writer.write_all(b"half of the new file")?;
            Err(std::io::Error::other("gave up"))
        });
        assert_eq!(
            result.err().map(|error| error.to_string()).as_deref(),
            Some("gave up")
        );
        assert_eq!(fs::read(&path)?, b"old");
        assert_eq!(
            names(directory.path())?,
            [std::ffi::OsString::from("out.bin")]
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn writing_through_a_link_replaces_the_linked_file_and_keeps_the_link()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let folder = directory.path().join("real");
        fs::create_dir(&folder)?;
        let real = folder.join("out.bin");
        fs::write(&real, b"old")?;
        let link = directory.path().join("link.bin");
        std::os::unix::fs::symlink(&real, &link)?;
        write_atomically(&link, b"new")?;
        assert!(fs::symlink_metadata(&link)?.file_type().is_symlink());
        assert_eq!(fs::read(&real)?, b"new");
        assert_eq!(names(&folder)?, [std::ffi::OsString::from("out.bin")]);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_missing_file_is_an_error_and_stays_a_link() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let link = directory.path().join("link.bin");
        std::os::unix::fs::symlink(directory.path().join("gone.bin"), &link)?;
        let error = write_atomically(&link, b"new")
            .err()
            .ok_or("it was written")?;
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(
            error
                .to_string()
                .starts_with("the link points to a file that cannot be found"),
            "{error}"
        );
        assert!(fs::symlink_metadata(&link)?.is_symlink());
        assert_eq!(
            names(directory.path())?,
            [std::ffi::OsString::from("link.bin")]
        );
        Ok(())
    }

    #[test]
    fn a_path_that_is_not_a_link_is_left_as_it_is() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // On macOS the temporary folder is itself behind a link, which stays.
        let path = directory.path().join("out.bin");
        assert_eq!(real_path(&path)?, path);
        fs::write(&path, b"old")?;
        assert_eq!(real_path(&path)?, path);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_permissions() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        // A new file is written as usual.
        write_atomically(&path, b"old")?;
        assert_eq!(fs::read(&path)?, b"old");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        write_atomically(&path, b"new")?;
        assert_eq!(fs::read(&path)?, b"new");
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        Ok(())
    }

    #[test]
    fn display_stems_drop_the_last_extension_and_are_as_safe_as_names() {
        assert_eq!(
            display_stem(Path::new("/music/default pattern.json")),
            "default pattern"
        );
        assert_eq!(display_stem(Path::new("/music/a.b.json")), "a.b");
        assert_eq!(display_stem(Path::new("/music/kick")), "kick");
        assert_eq!(display_stem(Path::new("/music/a\nb.json")), "a\u{fffd}b");
        // A path with no file name is shown as it is.
        assert_eq!(display_stem(Path::new("/")), "/");
    }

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

    #[test]
    fn a_name_as_long_as_the_disk_allows_can_be_written() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(format!("{}.json", "a".repeat(250)));
        write_atomically(&path, b"new")?;
        assert_eq!(fs::read(&path)?, b"new");
        assert_ne!(
            temporary_name(OsStr::new("a")),
            temporary_name(OsStr::new("b"))
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn only_a_disk_that_cannot_be_asked_to_sync_is_forgiven() {
        use std::io::{Error, ErrorKind};
        assert!(forgive_no_sync(Ok(())).is_ok());
        for error in [
            Error::from(ErrorKind::Unsupported),
            Error::from(ErrorKind::InvalidInput),
        ] {
            assert!(forgive_no_sync(Err(error)).is_ok());
        }
        for error in [
            Error::from(ErrorKind::StorageFull),
            Error::from(ErrorKind::QuotaExceeded),
            Error::from(ErrorKind::TimedOut),
            Error::from_raw_os_error(5),
        ] {
            assert!(forgive_no_sync(Err(error)).is_err());
        }
    }

    #[test]
    fn a_sync_timeout_leaves_the_original_and_no_temporary_file() -> Result<(), Box<dyn Error>> {
        use std::io::ErrorKind;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("out.bin");
        fs::write(&path, b"old")?;
        let save = |kind: ErrorKind| {
            write_and_sync(
                &path,
                |writer| writer.write_all(b"replacement"),
                |file| {
                    // The buffer has reached the temporary file, but the
                    // original is still in place when we ask for a sync.
                    assert_eq!(file.metadata()?.len(), 11);
                    assert_eq!(fs::read(&path)?, b"old");
                    Err(kind.into())
                },
            )
        };
        let result = save(ErrorKind::TimedOut).map_err(|error| error.kind());
        assert_eq!(result, Err(ErrorKind::TimedOut));
        assert_eq!(fs::read(&path)?, b"old");
        assert_eq!(names(directory.path())?, ["out.bin"]);

        // A network drive may have its own way to say sync is unsupported.
        save(ErrorKind::Other)?;
        assert_eq!(fs::read(&path)?, b"replacement");
        assert_eq!(names(directory.path())?, ["out.bin"]);
        Ok(())
    }

    #[test]
    fn a_read_only_file_is_not_replaced() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.json");
        fs::write(&path, b"old")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444))?;
        assert!(!can_be_written(&path));
        let kind = write_atomically(&path, b"new").map_err(|error| error.kind());
        assert_eq!(kind, Err(std::io::ErrorKind::PermissionDenied));
        assert_eq!(fs::read(&path)?, b"old");
        assert_eq!(names(directory.path())?.len(), 1);
        Ok(())
    }

    #[test]
    fn a_read_only_folder_is_noticed_before_anything_is_written() -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.json");
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o555))?;
        let promised = can_be_written(&path);
        let written = write_atomically(&path, b"new").is_ok();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o755))?;
        // Both are false, except for root, which may write here all the same.
        assert_eq!(promised, written);
        Ok(())
    }
}
