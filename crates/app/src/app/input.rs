//! What the keyboard, the pointer and the menu bar mean, before a frame is drawn.

use eframe::egui;

use super::DrumApp;
use crate::menu::MenuAction;
use syzygy::focus::{Press, leave_field_on_press};
use syzygy::widgets::space_was_pressed;
use syzygy_document::history::{Field, Gesture};

/// What was asked for before a frame is drawn, and what that did to the
/// control that had the keyboard.
pub(super) struct Input {
    /// What the shortcuts and the menu bar asked for.
    pub(super) requests: Vec<MenuAction>,
    /// Space was pressed, and nothing else wanted it.
    pub(super) space: bool,
    /// The control that lost the keyboard so that what was typed in it counts,
    /// and that is to get it back.
    pub(super) interrupted: Option<egui::Id>,
    /// A key still belongs to the field until the next pass.
    pub(super) typed: bool,
    /// What still has to settle before Play or a preview.
    pub(super) press: Press,
    /// A press outside a text field ended the typing in it.
    left_field: bool,
}

impl Input {
    /// How the changes of this frame are grouped into undo steps.
    pub(super) fn gesture(&self, ctx: &egui::Context) -> Gesture {
        // What was typed is a step of its own, apart from what the press begins.
        if self.left_field {
            Gesture::Idle
        } else {
            gesture_of(ctx)
        }
    }
}

impl DrumApp {
    /// Reads what there is to know before the window is drawn.
    pub(super) fn read_input(
        &mut self,
        ctx: &egui::Context,
        can_play: bool,
        replaced: bool,
        was_exporting: bool,
    ) -> Input {
        let waited = !self.window.deferred.is_empty() || self.agreed_after_export().is_some();
        let press = Press::current(ctx);
        let waiting = press == Press::Queued;
        let (requests, typed) = self.early_requests(ctx, can_play, was_exporting, waiting);
        let left_field = leave_field_on_press(ctx);
        // What was typed or turned just now counts first: it belongs in the file
        // that is about to be saved, and in the question about unsaved changes.
        // Settle a pending knob while the replacement is still silent. Leave
        // a text field alone unless there is a command that needs its value.
        let finish = (!typed && !requests.is_empty())
            || (!waiting && ((!typed && waited) || (replaced && !ctx.text_edit_focused())));
        let interrupted = (!self.is_asking() && finish)
            .then(|| syzygy::focus::finish_edit(ctx))
            .flatten();
        let space =
            !self.is_asking() && ctx.input(space_was_pressed) && !ctx.egui_wants_keyboard_input();
        Input {
            requests,
            space,
            interrupted,
            typed,
            press,
            left_field,
        }
    }

    /// Gives the keyboard back to the control that was interrupted, once no question
    /// is open. For egui, a question is still in front of it for a frame after that.
    pub(super) fn give_keyboard_back(&mut self, ctx: &egui::Context) {
        if self.interrupted.is_none() || self.is_asking() {
            return;
        }
        ctx.memory_mut(|memory| {
            if memory.top_modal_layer().is_none()
                && let Some(control) = self.interrupted.take()
            {
                memory.request_focus(control);
            }
        });
        ctx.request_repaint();
    }

    /// What the keyboard and the menu bar asked for since the last frame.
    ///
    /// This runs before the window is drawn, because of Undo and Redo: the
    /// native menu takes ⌘Z before egui sees the key, so while a text field
    /// has the keyboard the request is turned back into the key press for
    /// that field. Without a native menu the key reaches egui itself, and when
    /// no text field wants it, it is Undo or Redo of the pattern.
    fn early_requests(
        &mut self,
        ctx: &egui::Context,
        can_play: bool,
        was_exporting: bool,
        waiting: bool,
    ) -> (Vec<MenuAction>, bool) {
        let asking = self.is_asking();
        let quitting = self.pending_action() == Some(super::Then::Quit);
        let actions = &mut self.window.deferred;
        let typing = ctx.text_edit_focused();
        if !typing {
            ctx.input_mut(|input| take_history_shortcuts(input, actions));
        }
        // A Play held back for an edit must still be Play on the same output.
        if !can_play {
            actions.retain(|a| *a != MenuAction::TogglePlay);
        }
        let incoming = self.menu_events.iter().flat_map(|events| events.try_iter());
        actions.extend(incoming);
        // An export requested from the menu while the buttons were disabled
        // stays blocked even if the worker has just finished.
        if was_exporting {
            actions.retain(|a| !matches!(a, MenuAction::Export(_)));
        }
        // A key such as Escape can dismiss the question in this very
        // pass. An action it blocked must not outlive it.
        if asking {
            actions.retain(|a| a.is_global() && !(quitting && *a == MenuAction::Quit));
        }

        // Consume a shortcut before looking for a key that still has to
        // reach a field. Forwarding Undo to the field adds such a key.
        let mut typed = ctx.input(syzygy::focus::has_input_for_field);
        let mut requests = Vec::new();
        let mut deferred = false;
        actions.retain(|&action| {
            // File commands, Play and Undo must see the gesture queued
            // behind a field edit. Open retires it with the old pattern.
            let stop = action == MenuAction::TogglePlay && !can_play;
            if waiting
                && !stop
                && (deferred || !matches!(action, MenuAction::Open | MenuAction::OpenWebsite))
            {
                deferred = true;
                return true;
            }
            if !typed && typing && requests.is_empty() && forward_text_undo(ctx, action) {
                typed = true;
                return false;
            }
            if typed && !stop {
                return true;
            }
            requests.push(action);
            false
        });
        if !actions.is_empty() {
            ctx.request_repaint();
        }
        (requests, typed)
    }
}

/// `consume_key` collapses matching presses into one. Keep each shortcut
/// in order, even when Undo and Redo arrive together.
fn take_history_shortcuts(input: &mut egui::InputState, actions: &mut Vec<MenuAction>) {
    input.events.retain(|event| match event {
        egui::Event::Key {
            key: egui::Key::Z,
            pressed: true,
            modifiers,
            ..
        } if modifiers.matches_logically(egui::Modifiers::COMMAND) => {
            actions.push(if modifiers.shift {
                MenuAction::Redo
            } else {
                MenuAction::Undo
            });
            false
        }
        _ => true,
    });
}

/// What the user is doing that decides how changes to the pattern are grouped into undo steps.
fn gesture_of(ctx: &egui::Context) -> Gesture {
    let field = ctx
        .memory(egui::Memory::focused)
        .filter(|_| ctx.text_edit_focused());
    match field {
        Some(id) => Gesture::Typing(Field(id.value())),
        None if ctx.input(|input| input.pointer.any_down()) => Gesture::Dragging,
        None => nudged_slider(ctx).map_or(Gesture::Idle, Gesture::Nudging),
    }
}

/// The slider that a key moves in this frame, or that a screen reader does.
/// Sliders are what the arrows to the left and right are for in this window.
fn nudged_slider(ctx: &egui::Context) -> Option<Field> {
    use egui::accesskit::Action;
    let focus = ctx.memory(egui::Memory::focused);
    ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key: egui::Key::ArrowLeft | egui::Key::ArrowRight,
                pressed: true,
                ..
            } => focus.map(|id| Field(id.value())),
            egui::Event::AccessKitActionRequest(request)
                if matches!(request.action, Action::Increment | Action::Decrement) =>
            {
                Some(Field(request.target_node.0))
            }
            _ => None,
        })
    })
}

/// Hands Undo or Redo to the text field that has the keyboard, as the key
/// press it stands for, so that egui undoes the text. Returns whether `action`
/// was one of the two.
fn forward_text_undo(ctx: &egui::Context, action: MenuAction) -> bool {
    let modifiers = match action {
        MenuAction::Undo => egui::Modifiers::COMMAND,
        MenuAction::Redo => egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        _ => return false,
    };
    ctx.input_mut(|input| {
        input.events.push(egui::Event::Key {
            key: egui::Key::Z,
            physical_key: Some(egui::Key::Z),
            pressed: true,
            repeat: false,
            modifiers,
        });
    });
    true
}
