//! Leaving the pattern that is open: the questions about unsaved work, and closing the window.

use eframe::egui;

use super::DrumApp;
use crate::host::FileRequest;
use crate::menu::MenuAction;
use syzygy::notice::{Notice, Topic};
use syzygy_document::model::Model;
use syzygy_document::save_point::SavePoint;
use syzygy_document::storage;

/// What the user asked for that waits for an answer about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Then {
    /// Open another pattern.
    Open,
    /// Close the window.
    Quit,
}

/// What the unsaved-changes dialog is asking about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Confirmation {
    pub(super) then: Then,
    /// A delayed Discard belongs only to the question the user saw.
    opened: u64,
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

/// The decision about the document on screen.
#[derive(Debug, PartialEq, Default)]
pub(super) enum Phase {
    #[default]
    Editing,
    Asking(Confirmation),
    /// The pattern as it was when the user agreed to close after export.
    AfterExport(Box<Model>),
    Closing,
}

/// An unanswered question or an export agreement stays in force while
/// a close waits for the window to become visible or for typing to finish.
#[derive(Default)]
pub(super) struct Window {
    pub(super) phase: Phase,
    /// Keep Quit in order. Only an Undo that came first goes to a text field.
    pub(super) deferred: Vec<MenuAction>,
}

impl Window {
    pub(super) fn quitting(&self) -> bool {
        matches!(self.phase, Phase::AfterExport(_) | Phase::Closing)
            || self.deferred.contains(&MenuAction::Quit)
    }

    pub(super) fn request_quit(&mut self) {
        if !self.deferred.contains(&MenuAction::Quit) {
            self.deferred.push(MenuAction::Quit);
        }
    }

    pub(super) fn question(&self) -> Option<Confirmation> {
        match self.phase {
            Phase::Asking(question) => Some(question),
            Phase::Editing | Phase::AfterExport(_) | Phase::Closing => None,
        }
    }
}

impl DrumApp {
    /// An error cancels Quit. Keep the error visible and leave any Open
    /// question alone. A Play or Listen from before Quit must stay cancelled
    /// even if its sounds arrive in this frame.
    pub(super) fn export_failed(&mut self, ctx: &egui::Context, quit_requested: bool) {
        let closing = match self.window.phase {
            Phase::Editing | Phase::Closing => false,
            Phase::AfterExport(_) => true,
            Phase::Asking(question) => question.then == Then::Quit,
        };
        if closing {
            self.window.phase = Phase::Editing;
        }
        if closing || quit_requested {
            self.window
                .deferred
                .retain(|a| !matches!(a, MenuAction::Quit | MenuAction::TogglePlay));
            self.audio.cancel_play();
            self.playback.hush();
        }
        syzygy::focus::keep_error_visible(ctx);
    }

    /// Whether a question is on the screen, or is about to be.
    pub(super) fn is_asking(&self) -> bool {
        self.window.question().is_some() || self.recovered.is_some()
    }

    /// Shows the question that is open, if any, and acts on an answer to it:
    /// what to do with changes that are not saved, or with a recovered pattern.
    pub(super) fn show_questions(&mut self, ctx: &egui::Context) {
        if let Some(question) = self.window.question()
            && let Some(answer) = ask_about_unsaved(ctx, &self.file_label(), question)
        {
            self.answer(answer, ctx);
        }
        if self.window.phase != Phase::Closing
            && self.recovered.is_some()
            && let Some(offer) = offer_recovery(ctx)
        {
            self.settle_offer(offer);
        }
    }

    /// Closing at the recovery offer defers it. The draft behind it already
    /// has a session copy and must not trigger a second dialog.
    fn confirmation_for(&self, then: Then, ctx: &egui::Context) -> Option<Confirmation> {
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
        Some(Confirmation {
            then,
            opened: ctx.cumulative_pass_nr(),
            discard_hint,
        })
    }

    /// A blocking file may have moved since startup. Check once when the
    /// dialog opens. The final write still checks the destination again.
    fn quit_discard_hint(&self) -> &'static str {
        let session = self.session_path.as_deref();
        if session.is_some_and(|path| storage::session::can_keep_draft(path, &self.model)) {
            "If you discard, Syzygy will try to reopen this draft as Untitled."
        } else if self
            .save_point
            .to_recover(&self.model)
            .is_some_and(|wanted| self.copy.can_offer(&wanted))
        {
            if self.model.invalid_notation_rows().is_empty() {
                "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of these changes."
            } else {
                "Session storage is unavailable. If you discard, Syzygy can keep a recovery copy of the playable changes. Unfinished notation will be lost."
            }
        } else {
            "Session storage is unavailable. Discarding will lose these changes."
        }
    }

    /// The action waiting for an answer to the unsaved-changes dialog.
    pub(super) fn pending_action(&self) -> Option<Then> {
        self.window.question().map(|question| question.then)
    }

    /// Does `then` now, or first asks what to do about the unsaved changes there are.
    pub(super) fn ask_first(&mut self, then: Then, ctx: &egui::Context) {
        if let Some(question) = self.confirmation_for(then, ctx) {
            // A button that was pressed still has the keyboard. With a question open
            // already, that is one of its own.
            if self.window.question().is_none() {
                self.interrupted = ctx.memory(egui::Memory::focused);
            }
            self.window.phase = Phase::Asking(question);
            ctx.request_repaint();
        } else {
            self.window.phase = Phase::Editing;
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
        self.window.phase = Phase::Closing;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Keeps the window open until the running export has finished, so that the
    /// export is not cut off and no temporary file is left behind.
    fn close_after_export(&mut self, ctx: &egui::Context) {
        self.window.phase = Phase::AfterExport(Box::new(self.model.clone()));
        let text = "Closing when the export has finished…";
        self.tell_about_export(Notice::info(text).until_replaced());
        ctx.request_repaint();
    }

    /// Acts on the answer to the offer to bring back the pattern of the last session.
    ///
    /// A restored pattern belongs to no file and counts as edited, so closing the
    /// window asks about it. The copy stays on the disk until the pattern is
    /// somewhere else.
    pub(super) fn settle_offer(&mut self, offer: Offer) {
        let recovered = self.recovered.take();
        if let Some(model) = recovered.filter(|_| offer == Offer::Restore) {
            self.replace_pattern(model, SavePoint::Recovered);
            self.tell(Notice::info("Restored the pattern that was not saved"));
        }
    }

    /// Acts on the answer to the question about unsaved changes.
    pub(super) fn answer(&mut self, answer: Answer, ctx: &egui::Context) {
        let Some(then) = self.pending_action() else {
            return;
        };
        self.window.phase = Phase::Editing;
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

    /// The pattern the user agreed to close, once the export has finished.
    pub(super) fn agreed_after_export(&self) -> Option<&Model> {
        match &self.window.phase {
            Phase::AfterExport(agreed) if self.export.is_none() => Some(agreed),
            _ => None,
        }
    }

    /// A pattern changed during the wait is asked about again.
    pub(super) fn close_if_waiting(&mut self, ctx: &egui::Context, field_busy: bool) {
        let Some(agreed) = self.agreed_after_export() else {
            return;
        };
        if field_busy {
            ctx.request_repaint();
        } else if *agreed == self.model {
            self.close(ctx);
        } else {
            self.ask_first(Then::Quit, ctx);
        }
    }
}

/// Draws the offer to bring back the pattern of the last session and returns the answer, once given.
fn offer_recovery(ctx: &egui::Context) -> Option<Offer> {
    ask(
        ctx,
        "Unsaved pattern",
        None,
        &["Syzygy ended while the pattern had changes that were not saved."],
        &[
            ("Restore it", Offer::Restore),
            ("Discard it", Offer::Discard),
        ],
        // Neither can be taken back, so no key stands for one of them.
        None,
    )
}

/// Draws the question about unsaved changes and returns the answer, once given.
fn ask_about_unsaved(ctx: &egui::Context, name: &str, question: Confirmation) -> Option<Answer> {
    let what = format!("{name} has changes that are not saved.");
    let lines: Vec<&str> = [what.as_str()]
        .into_iter()
        .chain(question.discard_hint)
        .collect();
    ask(
        ctx,
        "Unsaved changes",
        Some(question.opened),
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
    opened: Option<u64>,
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
        ui.push_id(opened, |ui| {
            ui.horizontal(|ui| {
                for (label, choice) in answers {
                    if ui.button(*label).clicked() {
                        answer = Some(*choice);
                    }
                }
            })
        });
    });
    answer
}
