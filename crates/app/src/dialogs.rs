//! The native file dialogs, and nothing else.
//!
//! Showing a dialog needs a person to answer it, so this file is left out of
//! the coverage measurement (see `COVERAGE.md`). It holds no decisions: which
//! kind of file it is, is in `host.rs`, and what to do with it in `app/`, which the tests drive
//! with a fake [`Host`](crate::host::Host).

use std::path::PathBuf;

use rfd::FileDialog;

use crate::host::{FileRequest, Suggestion};

/// Shows the dialog for `request` and returns the chosen path.
pub fn pick(request: FileRequest, suggestion: &Suggestion) -> Option<PathBuf> {
    let mut dialog = FileDialog::new();
    if let Some(folder) = &suggestion.folder {
        dialog = dialog.set_directory(folder);
    }
    if let Some(name) = &suggestion.name {
        dialog = dialog.set_file_name(name);
    }
    let (label, extension) = request.file_type();
    let dialog = dialog.add_filter(label, &[extension]);
    if request.general_name().is_some() {
        dialog.save_file()
    } else {
        dialog.pick_file()
    }
}
