//! Leaving the pattern that is open: the questions about unsaved work, and closing the window.

use eframe::egui;

use super::DrumApp;
use crate::document::SavePoint;
use crate::host::FileRequest;
use crate::{recovery, storage};
use syzygy::model::Model;
use syzygy::notice::{Notice, Topic};

/// What the user asked for that waits for an answer about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    /// Open another pattern.
    Open,
    /// Close the window.
    Quit,
}

/// What the unsaved-changes dialog is asking about.
#[derive(Clone, Copy)]
pub(super) struct Confirmation {
    pub(super) then: Then,
    /// Only Quit can keep a draft for the next launch.
    pub(super) discard_hint: Option<&'static str>,
}

/// The user's answer to the question about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    /// Save, then do what was asked.
    Save,
    /// Continue without writing to the pattern file.
    Discard,
    /// Do nothing.
    Cancel,
}

/// The user's answer to the offer to bring back a pattern from the last session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offer {
    /// Use the pattern.
    Restore,
    /// Forget the pattern.
    Discard,
}

/// Whether the window is still in use or is being closed for good.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Window {
    /// In use: closing it asks about unsaved changes first.
    Open,
    /// The user asked to close while an export was running. The window closes
    /// when the export ends. Holds the pattern as it was then, so that later
    /// changes are asked about.
    ClosingAfterExport(Box<Model>),
    /// Closing, with the user's say already had.
    Closing,
}

impl DrumApp {
    /// Shows the question that is open, if any, and acts on an answer to it:
    /// what to do with changes that are not saved, or with a recovered pattern.
    pub(super) fn show_questions(&mut self, ctx: &egui::Context) {
        if let Some(question) = self.confirm
            && let Some(answer) = ask_about_unsaved(ctx, &self.file_label(), question.discard_hint)
        {
            self.answer(answer, ctx);
        }
        if self.recovered.is_some()
            && let Some(offer) = offer_recovery(ctx)
        {
            self.settle_offer(offer);
        }
    }

    /// Closing at the recovery offer defers it. The draft behind it already
    /// has a session copy and must not trigger a second dialog.
    fn confirmation_for(&self, then: Then) -> Option<Confirmation> {
        if self.recovered.is_some() {
            return None;
        }
        let discard_hint = match then {
            Then::Open if self.is_edited() => None,
            Then::Quit if self.save_point.has_new_edits(&self.model) => {
                Some(self.quit_discard_hint())
            }
            _ => return None,
        };
        Some(Confirmation { then, discard_hint })
    }

    /// A blocking file may have moved since startup. Check once when the
    /// dialog opens. The final write still checks the destination again.
    fn quit_discard_hint(&self) -> &'static str {
        if self.session_path.as_deref().is_some_and(|path| {
            self.save_point.path() != Some(path) && storage::session::can_be_written(path)
        }) {
            "If you discard, Syzygy will try to reopen this draft as Untitled."
        } else {
            "Session storage is unavailable. Discarding will lose these changes."
        }
    }

    /// The action waiting for an answer to the unsaved-changes dialog.
    #[cfg(test)]
    pub(super) fn pending_action(&self) -> Option<Then> {
        self.confirm.map(|question| question.then)
    }

    /// Does `then` now, or first asks what to do about the unsaved changes there are.
    pub(super) fn ask_first(&mut self, then: Then, ctx: &egui::Context) {
        // A new request replaces a close that was waiting for an export.
        self.window = Window::Open;
        if let Some(question) = self.confirmation_for(then) {
            self.confirm = Some(question);
            ctx.request_repaint();
        } else {
            self.carry_on(then, ctx);
        }
    }

    /// Does what the user asked for, the changes having been dealt with.
    fn carry_on(&mut self, then: Then, ctx: &egui::Context) {
        match then {
            Then::Open => {
                if let Some(path) = self.pick(ctx, FileRequest::OpenPattern) {
                    self.open_from(&path);
                }
            }
            Then::Quit if self.export.is_some() => self.close_after_export(ctx),
            Then::Quit => self.close(ctx),
        }
    }

    /// Closes the window, with the user's say already had.
    fn close(&mut self, ctx: &egui::Context) {
        self.window = Window::Closing;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Keeps the window open until the running export has finished, so that the
    /// export is not cut off and no temporary file is left behind.
    fn close_after_export(&mut self, ctx: &egui::Context) {
        self.window = Window::ClosingAfterExport(Box::new(self.model.clone()));
        let text = "Closing when the export has finished…";
        self.tell_about_export(Notice::info(text).until_replaced());
        ctx.request_repaint();
    }

    /// Acts on the answer to the offer to bring back the pattern of the last session.
    ///
    /// A restored pattern belongs to no file and counts as edited, so closing the
    /// window asks about it. The copy stays on the disk until the pattern is
    /// somewhere else: it is the only one there is.
    pub(super) fn settle_offer(&mut self, offer: Offer) {
        let recovered = self.recovered.take();
        match recovered.filter(|_| offer == Offer::Restore) {
            Some(model) => {
                self.replace_pattern(model, SavePoint::Recovered);
                self.tell(Notice::info("Restored the pattern that was not saved"));
            }
            None => self.remove_recovery_copy(),
        }
    }

    /// Deletes the recovery copy: what is in it is not needed any more.
    pub(super) fn remove_recovery_copy(&self) {
        if let Some(path) = &self.recovery_path {
            recovery::remove(path);
        }
    }

    /// From now on the pattern is safe at `save_point`. The recovery copy that it
    /// was restored from, if it was, has done its duty.
    pub(super) fn set_save_point(&mut self, save_point: SavePoint) {
        if matches!(self.save_point, SavePoint::Recovered) {
            self.remove_recovery_copy();
        }
        self.save_point = save_point;
    }

    /// Acts on the answer to the question about unsaved changes.
    pub(super) fn answer(&mut self, answer: Answer, ctx: &egui::Context) {
        let Some(Confirmation { then, .. }) = self.confirm.take() else {
            return;
        };
        match answer {
            Answer::Cancel => {}
            Answer::Discard => self.carry_on(then, ctx),
            Answer::Save => {
                if !self.save(ctx) {
                    return;
                }
                // Invalid text is not in the file, so going on would lose it.
                if self.is_edited() {
                    self.hold_back(then);
                } else {
                    self.carry_on(then, ctx);
                }
            }
        }
    }

    /// Adds to the notice of a save that left invalid text out why `then` did not follow.
    fn hold_back(&mut self, then: Then) {
        let why = match then {
            Then::Open => "Not opening another pattern: correct or discard that text",
            Then::Quit => "Not closing: correct or discard that text",
        };
        let saved = self.notices.take(Topic::Action).map(|notice| notice.text);
        self.tell(Notice::warning(format!(
            "{}. {why}",
            saved.unwrap_or_default()
        )));
    }

    /// Keeps a close request from closing a window with unsaved changes or with
    /// an export running: the question is asked first, then the export is
    /// waited for. A close the app sent itself goes through.
    pub(super) fn handle_close_request(&mut self, ctx: &egui::Context) {
        let requested = ctx.input(|input| input.viewport().close_requested());
        if !requested || self.window == Window::Closing {
            return;
        }
        if let Some(question) = self.confirmation_for(Then::Quit) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.window = Window::Open;
            self.confirm = Some(question);
        } else if self.export.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_after_export(ctx);
        }
    }

    /// Carries out a close that waited for an export, once no export is
    /// running. A pattern changed during the wait is asked about again.
    pub(super) fn close_if_waiting(&mut self, ctx: &egui::Context) {
        if self.export.is_none()
            && let Window::ClosingAfterExport(agreed) = &self.window
        {
            if **agreed == self.model {
                self.close(ctx);
            } else {
                self.ask_first(Then::Quit, ctx);
            }
        }
    }
}

/// Draws the offer to bring back the pattern of the last session and returns the answer, once given.
fn offer_recovery(ctx: &egui::Context) -> Option<Offer> {
    ask(
        ctx,
        "Unsaved pattern",
        &["Syzygy was ended by the system while the pattern had changes that were not saved."],
        &[
            ("Restore it", Offer::Restore),
            ("Discard it", Offer::Discard),
        ],
        // Neither can be taken back, so no key stands for one of them.
        None,
    )
}

/// Draws the question about unsaved changes and returns the answer, once given.
fn ask_about_unsaved(
    ctx: &egui::Context,
    name: &str,
    discard_hint: Option<&str>,
) -> Option<Answer> {
    let what = format!("{name} has changes that are not saved.");
    let lines: Vec<&str> = [what.as_str()].into_iter().chain(discard_hint).collect();
    ask(
        ctx,
        "Unsaved changes",
        &lines,
        &[
            ("Save changes", Answer::Save),
            ("Discard changes", Answer::Discard),
            ("Cancel", Answer::Cancel),
        ],
        Some(Answer::Cancel),
    )
}

/// Draws a question over the window, with a button for each of the `answers`,
/// and returns the one that was clicked. Escape gives the answer `escape`, if
/// there is one.
fn ask<T: Copy>(
    ctx: &egui::Context,
    heading: &str,
    lines: &[&str],
    answers: &[(&str, T)],
    escape: Option<T>,
) -> Option<T> {
    let pressed = ctx.input(|input| input.key_pressed(egui::Key::Escape));
    let mut answer = escape.filter(|_| pressed);
    egui::Modal::new(egui::Id::unique(heading)).show(ctx, |ui| {
        ui.heading(heading);
        for line in lines {
            ui.label(*line);
        }
        ui.horizontal(|ui| {
            for (label, choice) in answers {
                if ui.button(*label).clicked() {
                    answer = Some(*choice);
                }
            }
        });
    });
    answer
}
