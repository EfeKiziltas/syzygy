//! The native file dialogs, and nothing else.
//!
//! Showing a dialog needs a person to answer it, so this file is left out of
//! the coverage measurement (see `COVERAGE.md`). It holds no decisions: what
//! to do with the chosen file is decided in `app.rs`, which the tests drive
//! with a fake [`Host`](crate::host::Host).

use std::path::PathBuf;

use rfd::FileDialog;

use crate::host::FileRequest;

/// Shows the dialog for `request` and returns the chosen path.
pub fn pick(request: FileRequest) -> Option<PathBuf> {
    let dialog = FileDialog::new();
    match request {
        FileRequest::OpenPattern => dialog.add_filter("Pattern", &["json"]).pick_file(),
        FileRequest::SavePattern => dialog
            .add_filter("Pattern", &["json"])
            .set_file_name("pattern.json")
            .save_file(),
        FileRequest::ExportMidi => dialog
            .add_filter("MIDI file", &["mid"])
            .set_file_name("pattern.mid")
            .save_file(),
        FileRequest::ExportWav => dialog
            .add_filter("WAV audio", &["wav"])
            .set_file_name("pattern.wav")
            .save_file(),
        FileRequest::ExportOverview => dialog
            .add_filter("SVG image", &["svg"])
            .set_file_name("overview.svg")
            .save_file(),
        FileRequest::LoadSound => dialog.add_filter("WAV audio", &["wav"]).pick_file(),
    }
}
