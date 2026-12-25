//! What is written down so that no work is lost: the copy of unsaved changes
//! while the app runs, and what the next launch starts with.

use eframe::egui;

use super::DrumApp;
use super::closing::Window;
use crate::document::SavePoint;
use crate::storage;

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
        if let Some(wait) = self.copy.wait(now) {
            ctx.request_repaint_after(wait);
        }
    }

    /// Leaves the files for the next launch as the app ends.
    ///
    /// An ordinary quit resumes automatically. When the system ends the app,
    /// unsaved edits are in the recovery copy, and declining that leads back to
    /// the last saved file.
    pub(super) fn keep_for_next_launch(&mut self) {
        // Quitting at the recovery question must leave both copies alone.
        if self.recovered.is_some() {
            return;
        }
        let by_system = match &self.window {
            Window::Open => true,
            Window::ClosingAfterExport(agreed) => **agreed != self.model,
            Window::Closing => false,
        };
        if by_system {
            // First: there may be little time left.
            let wanted = self.save_point.to_recover(&self.model);
            self.copy.write_now(wanted.as_deref());
            self.write_session(false);
        } else if self.write_session(self.save_point.has_new_edits(&self.model)) {
            self.copy.write_now(None);
        }
    }

    /// Writes what the next launch starts with: the draft, when the user
    /// `discarded` its changes, or else the file that is open. Returns `false`
    /// when that draft could not be written, so that a copy of it is worth keeping.
    fn write_session(&self, discarded: bool) -> bool {
        let Some(path) = &self.session_path else {
            return true;
        };
        if self.save_point.path() == Some(path) {
            return true;
        }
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
