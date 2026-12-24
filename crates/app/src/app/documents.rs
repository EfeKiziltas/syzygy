//! The files a user works with: opening and saving patterns, choosing sound files, and the window title.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::DrumApp;
use crate::document::SavePoint;
use crate::host::{FileRequest, suggestion};
use crate::storage;
use syzygy::files::{display_name, display_stem};
use syzygy::model::SoundChoice;
use syzygy::notice::Notice;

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
        path
    }

    /// Shows the dialog for `request`, proposing a name and folder after the open file.
    fn ask_for_file(&mut self, request: FileRequest) -> Option<PathBuf> {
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

    /// Makes `row` play the WAV file at `path`.
    ///
    /// A file that is new to the pattern is not read here: that happens when
    /// the arrangement is built, where a problem falls back to the built-in
    /// sound and is reported in a notice.
    pub(super) fn set_custom_sound(&mut self, row: usize, path: PathBuf) {
        // Picking a file again usually means it changed, so it is read
        // afresh. If it is the same, its sound keeps its buffer, and what is
        // ringing on any track that uses it rings on.
        self.library.reread(&path);
        self.model.set_sound(row, SoundChoice::Custom(path));
        // The same file picked again leaves the model as it was, although
        // what is in the file may have changed.
        self.audio.forget_arrangement();
        self.sounds.say_again();
    }

    /// Replaces the model with the pattern in the file at `path` and tells the user.
    ///
    /// On failure the current model is left as it was.
    pub(super) fn open_from(&mut self, path: &Path) {
        match storage::load(path) {
            Ok(model) => {
                self.save_point = SavePoint::in_file(path.to_owned(), &model);
                self.history.reset(&model);
                self.model = model;
                // A sound file of this pattern replaced since it was read is read again.
                self.library.retain_used(&self.model.rows);
                self.library.reread_changed();
                // The audio thread is given an opened pattern whole, even one
                // that equals what it has: its sound files may have changed.
                self.audio.forget_everything();
                self.sounds.say_again();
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
    pub(super) fn save(&mut self, ctx: &egui::Context) -> bool {
        match self.save_point.path().map(Path::to_owned) {
            Some(path) => self.save_to(&path),
            None => self.save_as(ctx),
        }
    }

    /// Asks where to save and saves there. Returns whether the pattern was saved.
    pub(super) fn save_as(&mut self, ctx: &egui::Context) -> bool {
        self.pick(ctx, FileRequest::SavePattern)
            .is_some_and(|path| self.save_to(&path))
    }

    /// Writes the model to the file at `path` and tells the user.
    /// Returns whether it worked, in which case this is now the current file.
    pub(super) fn save_to(&mut self, path: &Path) -> bool {
        let result = storage::save(path, &self.model);
        let saved = result.is_ok();
        if saved {
            self.save_point = SavePoint::in_file(path.to_owned(), &self.model);
        }
        self.tell(match result {
            Ok(()) => saved_notice(path, &self.model.invalid_notation_rows()),
            Err(error) => Notice::error(format!("Could not save {}: {error}", display_name(path))),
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
