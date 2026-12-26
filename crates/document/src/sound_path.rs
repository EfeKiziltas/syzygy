//! How the path of a sound file is written in another file.
//!
//! A file in the folder of that file, or below it, is written as a path from
//! the folder (with `/` between the parts), so that a folder with its sounds
//! can be moved or shared. Any other is written as an absolute path. A path from
//! the folder may not leave it. Where there is no folder to start from, only
//! absolute paths are written and read.

use std::path::{Component, Path, PathBuf};

use thiserror::Error;

/// Why the path of a sound file cannot be written or read.
#[derive(Debug, Error)]
pub enum SoundPathError {
    /// The current folder of a sound already used for playback is unknown.
    #[error("could not find the folder of a sound file: {0}")]
    Resolve(#[from] std::io::Error),
    /// It cannot be written as text without losing part of it.
    #[error("the path of a sound file is not text (UTF-8), so it cannot be saved: {}", .0.display())]
    NotText(PathBuf),
    /// It is neither absolute nor a way into the folder.
    #[error("the sound path {} must be absolute or stay inside the pattern's folder", .0.display())]
    Leaves(PathBuf),
    /// There is no folder that it could start from.
    #[error("the sound path {} must be absolute", .0.display())]
    NotAbsolute(PathBuf),
}

/// The path of a sound file as written in a file in the folder `dir`, from which
/// [`from_written`] can always tell the file again.
///
/// # Errors
///
/// Returns [`SoundPathError::NotText`] for a path that is not UTF-8,
/// [`SoundPathError::NotAbsolute`] for a relative one when there is no folder,
/// [`SoundPathError::Leaves`] if a relative path leaves that folder, and
/// [`SoundPathError::Resolve`] if the working folder is unavailable.
pub fn to_text(path: &Path, dir: Option<&Path>) -> Result<String, SoundPathError> {
    let not_text = || SoundPathError::NotText(path.to_owned());
    let Some(dir) = dir else {
        return absolute(path)?
            .to_str()
            .map(str::to_owned)
            .ok_or_else(not_text);
    };
    // Playback resolves an in-memory path from the working folder. Only a
    // relative path *in the saved file* starts at the pattern's folder.
    let resolved;
    let path = if path.is_relative() {
        check_relative(path)?;
        resolved = std::path::absolute(path)?;
        resolved.as_path()
    } else {
        path
    };
    let inside = dir
        .is_absolute()
        .then(|| path.strip_prefix(dir).ok())
        .flatten()
        .filter(|inside| check_relative(inside).is_ok());
    let Some(inside) = inside else {
        return path.to_str().map(str::to_owned).ok_or_else(not_text);
    };
    let parts: Option<Vec<&str>> = inside
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect();
    parts.map(|parts| parts.join("/")).ok_or_else(not_text)
}

/// The sound file that `written` in a file in the folder `dir` stands for.
///
/// # Errors
///
/// Returns [`SoundPathError::Leaves`] for a relative path that does not stay
/// inside the folder, and [`SoundPathError::NotAbsolute`] for any relative path
/// when there is no folder.
pub fn from_written(written: &Path, dir: Option<&Path>) -> Result<PathBuf, SoundPathError> {
    if written.is_absolute() {
        return Ok(written.to_owned());
    }
    let Some(dir) = dir else {
        return absolute(written).map(Path::to_owned);
    };
    check_relative(written)?;
    Ok(dir.join(written))
}

fn check_relative(written: &Path) -> Result<(), SoundPathError> {
    let stays_inside = !written.as_os_str().is_empty()
        && written
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if !stays_inside {
        return Err(SoundPathError::Leaves(written.to_owned()));
    }
    Ok(())
}

/// `path`, if it says where it is from the start.
fn absolute(path: &Path) -> Result<&Path, SoundPathError> {
    if path.is_absolute() {
        Ok(path)
    } else {
        Err(SoundPathError::NotAbsolute(path.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error;

    /// An absolute path on the system the test runs on.
    fn at(parts: &str) -> PathBuf {
        std::env::temp_dir().join(parts)
    }

    #[test]
    fn a_file_inside_the_folder_is_written_from_it() -> Result<(), Box<dyn Error>> {
        let dir = at("songs");
        let inside = dir.join("sounds").join("kick.wav");
        assert_eq!(to_text(&inside, Some(&dir))?, "sounds/kick.wav");
        let back = from_written(Path::new("sounds/kick.wav"), Some(&dir))?;
        assert_eq!(back, inside);
        // Anywhere else, and the folder itself, keep their whole path.
        for other in [at("kick.wav"), dir.clone()] {
            let text = to_text(&other, Some(&dir))?;
            assert_eq!(Some(text.as_str()), other.to_str());
            assert_eq!(from_written(Path::new(&text), Some(&dir))?, other);
        }
        // A folder that is not known has nothing to be relative to.
        let unknown = to_text(&inside, Some(Path::new("")))?;
        assert_eq!(Some(unknown.as_str()), inside.to_str());
        Ok(())
    }

    #[test]
    fn a_path_may_not_leave_the_folder() {
        for written in ["../kick.wav", "a/../../kick.wav", "./kick.wav", ""] {
            let read = from_written(Path::new(written), Some(&at("songs")));
            assert!(
                matches!(&read, Err(SoundPathError::Leaves(path)) if path == Path::new(written)),
                "{read:?}"
            );
        }
    }

    #[test]
    fn without_a_folder_only_whole_paths_will_do() -> Result<(), Box<dyn Error>> {
        let whole = at("kick.wav");
        let text = to_text(&whole, None)?;
        assert_eq!(from_written(Path::new(&text), None)?, whole);
        let relative = Path::new("kick.wav");
        for refused in [
            to_text(relative, None).map(drop),
            from_written(relative, None).map(drop),
        ] {
            assert!(matches!(refused, Err(SoundPathError::NotAbsolute(_))));
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_text_is_not_written() {
        use std::os::unix::ffi::OsStrExt as _;
        let odd = at("songs").join(std::ffi::OsStr::from_bytes(b"\xff.wav"));
        for dir in [None, Some(at("songs")), Some(at("elsewhere"))] {
            let text = to_text(&odd, dir.as_deref());
            assert!(matches!(text, Err(SoundPathError::NotText(path)) if path == odd));
        }
    }
}
