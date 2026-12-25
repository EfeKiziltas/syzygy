//! What the keyboard, the pointer and the menu bar mean, before a frame is drawn.

use eframe::egui;

use super::DrumApp;
use crate::menu::MenuAction;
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
    pub(super) fn read_input(&mut self, ctx: &egui::Context) -> Input {
        let requests = self.early_requests(ctx);
        let left_field = leave_field_on_press(ctx);
        // What was typed or turned just now counts first: it belongs in the file
        // that is about to be saved, and in the question about unsaved changes.
        let closing = ctx.input(|input| input.viewport().close_requested());
        // With a question open, nothing is typed: its buttons have the keyboard.
        let interrupted = (!self.is_asking() && (closing || !requests.is_empty()))
            .then(|| finish_typing(ctx))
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
    fn early_requests(&mut self, ctx: &egui::Context) -> Vec<MenuAction> {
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
        // What was typed before the menu was used is drawn first: a field that loses
        // the keyboard for the menu does not read its keys any more.
        if ctx.input(|input| input.events.iter().any(is_typed)) {
            ctx.request_repaint();
            return requests;
        }
        let asked: Vec<MenuAction> = self
            .menu_events
            .as_ref()
            .map_or_else(Vec::new, |events| events.try_iter().collect());
        for action in asked {
            if !(typing && forward_text_undo(ctx, action)) {
                requests.push(action);
            }
        }
        requests
    }
}

/// Whether `event` is a letter or the press of a key.
fn is_typed(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::Text(_) | egui::Event::Key { pressed: true, .. }
    )
}

/// Takes the keyboard from a text field when the pointer is pressed outside it,
/// or a screen reader presses something. egui does so for a click, but not when a
/// slider is dragged: the keys would go on writing in the field. Nor for a screen
/// reader: a number that is typed would not count for the Save that it presses.
/// Returns whether it did so.
fn leave_field_on_press(ctx: &egui::Context) -> bool {
    let pressed = ctx.input(|input| {
        let pressed = input.pointer.any_pressed();
        input.pointer.interact_pos().filter(|_| pressed)
    });
    let field = ctx
        .memory(egui::Memory::focused)
        .filter(|_| ctx.text_edit_focused());
    let Some(field) = field else {
        return false;
    };
    let by_pointer = pressed.is_some_and(|at| {
        let response = ctx.read_response(field);
        !response.is_some_and(|field| field.rect.contains(at))
    });
    let by_reader = ctx.input(|input| {
        input.events.iter().any(|event| {
            matches!(event, egui::Event::AccessKitActionRequest(request)
                if request.action == egui::accesskit::Action::Click
                    && request.target_node != field.accesskit_id())
        })
    });
    let leaves = by_pointer || by_reader;
    if leaves {
        ctx.memory_mut(|memory| memory.surrender_focus(field));
    }
    leaves
}

/// Takes the keyboard from the control that has it, so that a number that is
/// still being typed, or a knob that the keys are moving, counts in this frame.
/// So does a knob that the mouse still holds, which is let go of.
/// Returns that control, to give the keyboard back afterwards.
fn finish_typing(ctx: &egui::Context) -> Option<egui::Id> {
    ctx.stop_dragging();
    let focused = ctx.memory(egui::Memory::focused)?;
    ctx.memory_mut(|memory| memory.surrender_focus(focused));
    Some(focused)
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
