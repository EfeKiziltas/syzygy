//! The files a user works with: opening and saving patterns, choosing sound files, and the window title.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::DrumApp;
use crate::host::{FileRequest, suggestion};
use syzygy::notice::Notice;
use syzygy_document::files::{display_name, display_stem};
use syzygy_document::instrument::SoundListError;
use syzygy_document::save_point::SavePoint;
use syzygy_document::storage;

/// Shared wording for a chosen destination that the app itself maintains.
pub(super) fn reserved_notice(path: &Path) -> String {
    format!(
        "{}: Syzygy keeps a file of its own there. Choose another name",
        display_name(path)
    )
}

impl DrumApp {
    /// A draft needs a file even if it matches the starter groove. A named
    /// pattern counts as edited while a notation field has unfinished text.
    pub(super) fn is_edited(&self) -> bool {
        self.save_point.is_edited(&self.model)
    }

    /// The name of the current file, or "Untitled".
    pub(super) fn file_label(&self) -> String {
        self.save_point
            .path()
            .map_or_else(|| "Untitled".to_owned(), display_name)
    }

    /// The name of the file the pattern is in, without its extension, for the
    /// title of an exported overview; "Untitled" before it has a file.
    pub(super) fn file_stem(&self) -> String {
        self.save_point
            .path()
            .map_or_else(|| "Untitled".to_owned(), display_stem)
    }

    /// The text for the window's title bar: the file, whether it was edited, and the app.
    pub(super) fn window_title(&self) -> String {
        let edited = if self.is_edited() { " (edited)" } else { "" };
        format!("{}{edited} — Syzygy", self.file_label())
    }

    /// Sends the window title if it changed.
    pub(super) fn update_title(&mut self, ctx: &egui::Context) {
        let title = self.window_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Asks for a file with a native dialog; `None` if it is cancelled.
    ///
    /// Either way the window is drawn again, to show what the answer changed.
    pub(super) fn pick(&mut self, ctx: &egui::Context, request: FileRequest) -> Option<PathBuf> {
        let path = self.ask_for_file(request);
        ctx.request_repaint();
        let path = path?;
        if matches!(request, FileRequest::Export(_)) && self.reserved_destination(&path) {
            self.tell_about_export(Notice::error(format!(
                "Could not export {}",
                reserved_notice(&path)
            )));
            return None;
        }
        Some(path)
    }

    /// Shows the dialog for `request`, proposing a name and folder after the open file.
    fn ask_for_file(&mut self, request: FileRequest) -> Option<PathBuf> {
        // The window stands still until the dialog is answered.
        self.copy_now();
        let proposed = suggestion(request, self.save_point.path());
        self.host.pick_file(request, &proposed)
    }

    /// Asks for a WAV file with a native dialog and gives it to `row`.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in
    /// [`set_custom_sound`](Self::set_custom_sound), which needs no dialog.
    pub(super) fn run_sound_dialog(&mut self, row: usize) {
        if let Some(path) = self.ask_for_file(FileRequest::LoadSound) {
            self.set_custom_sound(row, path);
        }
    }

    /// Makes `row` play the WAV file at `path`: as one more sound of a made
    /// instrument, or as the track's own file with an instrument of the kit.
    ///
    /// A file that is new to the pattern is not read here: that happens when
    /// the arrangement is built, where a problem falls back to a synthesised
    /// sound and is reported in a notice.
    pub(super) fn set_custom_sound(&mut self, row: usize, path: PathBuf) {
        let Some(track) = self.model.rows.get_mut(row) else {
            return;
        };
        // Picking a file again usually means it changed, so it is read
        // afresh. If it is the same, its sound keeps its buffer, and what is
        // ringing on any track that uses it rings on.
        self.library.reread(&path);
        let id = Some(track.id);
        if track.instrument.made().is_none() {
            track.sound.file = Some(path);
            self.hear_change(id);
        } else if self.model.add_sound_file(row, &path) {
            self.hear_change(id);
        } else {
            self.tell(Notice::warning(format!(
                "Did not load {}: {}",
                display_name(&path),
                SoundListError::TooMany
            )));
        }
        // The same file picked again leaves the model as it was, although
        // what is in the file may have changed.
        self.ask_for_sounds();
    }

    /// Replaces the model with the pattern in the file at `path` and tells the user.
    ///
    /// On failure the current model is left as it was.
    pub(super) fn open_from(&mut self, path: &Path) {
        match storage::load(path) {
            Ok(model) => {
                let save_point = if self.copy.owns(path) {
                    // The app removes that file when it has done its duty.
                    SavePoint::Recovered
                } else {
                    SavePoint::in_file(path.to_owned(), &model)
                };
                self.replace_pattern(model, save_point);
                self.write_session(false);
                self.tell(Notice::info(format!("Opened {}", display_name(path))));
            }
            Err(error) => {
                self.tell(Notice::error(format!(
                    "Could not open {}: {error}",
                    display_name(path)
                )));
            }
        }
    }

    /// Saves to the current file, or asks where to when there is none.
    /// Returns whether the pattern was saved.
    ///
    /// A file that something else has changed since is left alone, and the user is
    /// told: Save would undo that change without a word.
    pub(super) fn save(&mut self, ctx: &egui::Context) -> bool {
        let SavePoint::File { path, holds } = &self.save_point else {
            return self.save_as(ctx);
        };
        let path = path.clone();
        if self.reserved_destination(&path) {
            return self.refuse_destination(&path);
        }
        let result = storage::save_document(&path, &self.model, Some(holds));
        self.finish_save(&path, result)
    }

    /// Asks where to save and saves there. Returns whether the pattern was saved.
    pub(super) fn save_as(&mut self, ctx: &egui::Context) -> bool {
        self.pick(ctx, FileRequest::SavePattern)
            .is_some_and(|path| self.save_to(&path))
    }

    fn reserved_destination(&self, path: &Path) -> bool {
        storage::reserved(path, self.host.data_folder().as_deref())
    }

    /// Writes the model to the chosen file and makes it current on success.
    pub(super) fn save_to(&mut self, path: &Path) -> bool {
        if self.reserved_destination(path) {
            return self.refuse_destination(path);
        }
        let result = storage::save_document(path, &self.model, None);
        self.finish_save(path, result)
    }

    fn refuse_destination(&mut self, path: &Path) -> bool {
        self.tell(Notice::error(format!(
            "Did not save {}",
            reserved_notice(path)
        )));
        false
    }

    fn finish_save(&mut self, path: &Path, result: Result<(), storage::StorageError>) -> bool {
        let saved = result.is_ok();
        if saved {
            self.save_point = SavePoint::in_file(path.to_owned(), &self.model);
            // Now, not only at the end: after a crash this file is opened again.
            self.write_session(false);
        }
        let name = display_name(path);
        self.tell(match result {
            Ok(()) => saved_notice(path, &self.model.invalid_notation_rows()),
            Err(storage::StorageError::Changed) => Notice::error(format!(
                "Did not save {name}: it was changed outside this window. Use Save as… to keep this pattern, or open {name} again to have the other one"
            )),
            Err(storage::StorageError::Check(error)) => Notice::error(format!(
                "Did not save {name}: could not see whether something else changed it ({error}). Use Save as… to keep this pattern"
            )),
            Err(error) => Notice::error(format!("Could not save {name}: {error}")),
        });
        saved
    }
}

/// The notice after a save: what was saved, and which tracks' notation text
/// (counted from 0 in `invalid`) it could not keep, because it is not valid
/// and the file holds the track's last valid cell instead.
fn saved_notice(path: &Path, invalid: &[usize]) -> Notice {
    let name = display_name(path);
    let numbers: Vec<String> = invalid
        .iter()
        .map(|index| (index + 1).to_string())
        .collect();
    match numbers.as_slice() {
        [] => Notice::info(format!("Saved {name}")),
        [one] => Notice::warning(format!(
            "Saved {name}, without the invalid text in track {one}"
        )),
        [first @ .., last] => Notice::warning(format!(
            "Saved {name}, without the invalid text in tracks {} and {last}",
            first.join(", ")
        )),
    }
}
