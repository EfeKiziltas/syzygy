//! What is written down so that no work is lost: the copy of unsaved changes
//! while the app runs, and what the next launch starts with.

use eframe::egui;

use super::DrumApp;
use super::closing::Phase;
use syzygy::notice::{Notice, Topic};
use syzygy_document::save_point::SavePoint;
use syzygy_document::storage;

impl DrumApp {
    /// Keeps the recovery copy in step with what would be lost, and asks to be
    /// called again when it is to be written.
    ///
    /// While the offer to restore is on screen, the copy is what is offered and
    /// stays as it is.
    pub(super) fn keep_copy(&mut self, ctx: &egui::Context) {
        if self.recovered.is_some() {
            return;
        }
        let now = self.host.now();
        let wanted = self.save_point.to_recover(&self.model);
        self.copy.keep(wanted.as_deref(), now);
        let problem = self.copy.is_failing().then(|| {
            Notice::error(
                "Cannot keep a copy of the unsaved changes, so a crash would lose them. Save to keep them",
            )
        });
        if self.notices.follow(Topic::Copy, problem, now) {
            ctx.request_repaint();
        }
        if let Some(wait) = self.copy.wait(now) {
            ctx.request_repaint_after(wait);
        }
    }

    /// Writes the settings of the app if they changed. While the mouse is down it
    /// waits, so that dragging a slider writes them once. A problem shows in the next
    /// frame, which comes after every click and every key.
    pub(super) fn keep_settings(&mut self, ctx: &egui::Context) {
        if ctx.input(|input| input.pointer.any_down()) {
            return;
        }
        self.settings_file.keep(self.settings);
        let problem = self.settings_file.problem();
        let problem = problem.map(|why| Notice::error(format!("Cannot keep the settings: {why}")));
        self.notices
            .follow(Topic::Settings, problem, self.host.now());
    }

    /// Has the newest unsaved changes in the copy without waiting.
    pub(super) fn copy_now(&mut self) {
        let wanted = self.save_point.to_recover(&self.model);
        self.copy.write_now(wanted.as_deref());
    }

    /// Leaves the files for the next launch as the app ends.
    ///
    /// An ordinary quit resumes automatically. When the system ends the app,
    /// unsaved edits are in the recovery copy, and declining that leads back to
    /// the last saved file.
    pub(super) fn keep_for_next_launch(&mut self) {
        // There is no window left to say it in if that fails.
        self.settings_file.keep_now(self.settings);
        // Quitting at the recovery question must leave both copies alone.
        if self.recovered.is_some() {
            return;
        }
        let by_system = match &self.window.phase {
            Phase::Editing | Phase::Asking(_) => true,
            Phase::AfterExport(agreed) => **agreed != self.model,
            Phase::Closing => false,
        };
        if by_system {
            // First: there may be little time left.
            self.copy_now();
            self.write_session(false);
        } else if self.write_session(self.save_point.has_new_edits(&self.model)) {
            self.copy.write_now(None);
        } else {
            self.copy_now();
        }
    }

    /// Writes what the next launch starts with: the draft, when the user
    /// `discarded` its changes, or else the file that is open. Returns `false`
    /// when that draft could not be written, so that a copy of it is worth keeping.
    pub(super) fn write_session(&self, discarded: bool) -> bool {
        let Some(path) = &self.session_path else {
            return true;
        };
        if discarded {
            // Discard leaves the original file alone and detaches the draft.
            return storage::session::write(path, &self.model, None).is_ok();
        }
        if let SavePoint::File { path: file, holds } = &self.save_point {
            // Even if recovery is declined, return to this file. Only its
            // saved contents may be used as a fallback if it goes missing.
            let _ = storage::session::write(path, holds, Some(file));
        }
        true
    }
}
