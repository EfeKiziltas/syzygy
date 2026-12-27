//! What the keyboard, the pointer and the menu bar mean, before a frame is drawn.

use eframe::egui;

use super::{Command, DrumApp};
use crate::menu::MenuAction;
use syzygy::focus::leave_field_on_press;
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
        shown: Option<Command>,
        replaced: bool,
    ) -> Input {
        let waited = !self.after_typing.is_empty();
        let can_play = !replaced && shown == Some(Command::Play);
        let (requests, typed) = self.early_requests(ctx, can_play);
        let left_field = leave_field_on_press(ctx);
        // What was typed or turned just now counts first: it belongs in the file
        // that is about to be saved, and in the question about unsaved changes.
        let closing = ctx.input(|input| input.viewport().close_requested());
        // Settle a pending knob while the replacement is still silent. Leave
        // a text field alone unless there is a command that needs its value.
        let finish = closing
            || (!typed && (waited || !requests.is_empty()))
            || (replaced && !ctx.text_edit_focused());
        let interrupted = (!self.is_asking() && finish)
            .then(|| syzygy::focus::finish_edit(ctx))
            .flatten();
        let space = ctx.input(space_was_pressed) && !ctx.egui_wants_keyboard_input();
        Input {
            requests,
            space,
            interrupted,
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
    fn early_requests(&mut self, ctx: &egui::Context, can_play: bool) -> (Vec<MenuAction>, bool) {
        let typing = ctx.text_edit_focused();
        let mut requests = Vec::new();
        if !typing {
            // The longer shortcut first: ⌘Z also matches a press with Shift.
            let command_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            if ctx.input_mut(|input| input.consume_key(command_shift, egui::Key::Z)) {
                requests.push(MenuAction::Redo);
            } else if ctx
                .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z))
            {
                requests.push(MenuAction::Undo);
            }
        }
        // A consumed Undo or Redo no longer belongs to the field being edited.
        let typed = ctx.input(|input| input.events.iter().any(is_typed));
        // Only Play can wait for an edit. It must still be Play on the same
        // output when the field commits. A Stop is always immediate.
        if !can_play {
            self.after_typing.retain(|a| *a != MenuAction::TogglePlay);
        }
        let incoming = self.menu_events.iter().flat_map(|events| events.try_iter());
        if typed {
            for action in incoming {
                if action == MenuAction::TogglePlay && !can_play {
                    requests.push(action);
                } else {
                    self.after_typing.push(action);
                }
            }
            if !self.after_typing.is_empty() {
                ctx.request_repaint();
            }
            return (requests, typed);
        }
        for action in self.after_typing.drain(..).chain(incoming) {
            if !(typing && forward_text_undo(ctx, action)) {
                requests.push(action);
            }
        }
        (requests, typed)
    }
}

/// Whether `event` is a letter or the press of a key.
fn is_typed(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Text(_) | egui::Event::Key { pressed: true, .. }
    )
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
