//! The native file dialogs, and nothing else.
//!
//! Showing a dialog needs a person to answer it, so this file is left out of
//! the coverage measurement (see `COVERAGE.md`). It holds no decisions: what
//! to do with the chosen file is decided in `app.rs`, which the tests drive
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
    match request {
        FileRequest::OpenPattern => dialog.add_filter("Pattern", &["json"]).pick_file(),
        FileRequest::SavePattern => dialog.add_filter("Pattern", &["json"]).save_file(),
        FileRequest::ExportMidi => dialog.add_filter("MIDI file", &["mid"]).save_file(),
        FileRequest::ExportWav => dialog.add_filter("WAV audio", &["wav"]).save_file(),
        FileRequest::ExportOverview => dialog.add_filter("SVG image", &["svg"]).save_file(),
        FileRequest::LoadSound => dialog.add_filter("WAV audio", &["wav"]).pick_file(),
    }
}
