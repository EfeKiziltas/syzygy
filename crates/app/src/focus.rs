//! Where the keyboard goes, and what a list is scrolled to.
//!
//! Two rules, which every part of the window has to keep:
//!
//! - A control of a track that is gone once it was pressed passes the keyboard on, so that who
//!   works without a mouse is not back at the start of the window. The mouse
//!   leaves the keyboard alone: see [`pass_to`].
//! - A list is scrolled to one place in a frame, as egui goes only to the last one
//!   it is given. What is to be shown comes before the control that the keyboard
//!   came to, since that is a part of it: see [`scroll_list`].

use eframe::egui::{self, Align, Context, Id, Memory, Rect, Ui};

/// Hold a native close request until a UI pass can commit edits and check
/// pending writes. Call from `App::logic`, which can run without `App::ui`.
/// Return `true` for the caller to remember the request. An approved close
/// must bypass this check.
#[must_use]
pub fn hold_close(ctx: &Context) -> bool {
    if !ctx.input(|i| i.viewport().close_requested()) {
        return false;
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
    restore_hidden(ctx);
    true
}

pub(crate) fn restore_hidden(ctx: &Context) {
    // On macOS egui-winit queries minimisation only at startup. A hidden
    // window can report just occlusion, and cannot take focus until restored.
    let hidden = ctx.input(|i| {
        let window = i.viewport();
        window.minimized == Some(true) || window.occluded == Some(true) || !i.raw.focused
    });
    if hidden {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

/// An edit still needs to reach its field in this UI pass. A command
/// that commits the field (such as Save or Quit) must wait one pass.
#[must_use]
pub fn has_input_for_field(input: &egui::InputState) -> bool {
    input.events.iter().any(for_field)
}

fn is_text(event: &egui::Event) -> bool {
    use egui::Event;
    matches!(
        event,
        Event::Text(_) | Event::Paste(_) | Event::Ime(egui::ImeEvent::Commit(_))
    )
}

fn for_field(event: &egui::Event) -> bool {
    use egui::Event;
    use egui::accesskit::{ActionData, ActionRequest};
    is_text(event)
        || matches!(
            event,
            Event::Cut
                | Event::Key { pressed: true, .. }
                | Event::AccessKitActionRequest(ActionRequest {
                    data: Some(ActionData::Value(_)),
                    ..
                })
        )
}

/// A release can still belong to a press delivered to the active editor.
/// Open retires the next press with its keys, including Space on Play.
#[must_use]
pub fn text_waiting(ctx: &Context) -> bool {
    ctx.plugin_or_default::<WindowEvents>()
        .lock()
        .after_edit
        .iter()
        .take_while(|event| !starts_press(event))
        .any(is_text)
}

/// Keep edits, presses and close commands in order at the frame boundary.
#[derive(Default)]
struct WindowEvents {
    after_edit: Vec<egui::Event>,
    commit_pass: bool,
    press: FieldPress,
    holding_audio_button: bool,
    output: OutputControls,
    old: OldInput,
    keep_open: bool,
}

/// Only a drag that ends typing needs a pass between press and release.
#[derive(Default)]
enum FieldPress {
    #[default]
    Idle,
    LeftField,
    StartDrag,
}

/// Events queued behind a field edit before the output was replaced.
/// They precede any fresh input, even when a second edit splits the queue.
#[derive(Default)]
struct OldInput {
    waiting: usize,
    replayed: usize,
    pointer_down: bool,
    released: bool,
}

impl OldInput {
    fn replay(&mut self, events: &[egui::Event]) {
        self.replayed = self.waiting.min(events.len());
        self.waiting -= self.replayed;
        self.released = false;
        if self.replayed == 0 && !self.pointer_down {
            return;
        }
        // A release can be followed by the next press in this same pass.
        for (index, event) in events.iter().enumerate() {
            if let egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed,
                ..
            } = event
            {
                if *pressed {
                    self.pointer_down = index < self.replayed;
                } else {
                    self.released = std::mem::take(&mut self.pointer_down);
                }
            }
        }
    }
}

/// egui gives up focus on a press before the field gets to read any
/// earlier keys in the same frame. Give the field that pass first.
fn press_after_edit(events: &[egui::Event], field: Id) -> Option<usize> {
    use egui::Event;
    let mut edited = false;
    let mut down = false;
    events.iter().position(|event| match event {
        Event::PointerButton { pressed: true, .. } => {
            down = true;
            edited
        }
        // egui hits the last position in the batch. Let the original
        // press claim its widget before a move or release reaches it.
        Event::PointerMoved(_) | Event::PointerButton { pressed: false, .. } => down,
        Event::AccessKitActionRequest(request)
            if request.action == egui::accesskit::Action::Click =>
        {
            edited || request.target_node != field.accesskit_id()
        }
        _ => {
            edited |= for_field(event);
            false
        }
    })
}

fn reader_click(event: &egui::Event) -> bool {
    matches!(event, egui::Event::AccessKitActionRequest(request) if request.action == egui::accesskit::Action::Click)
}

// The text event paired with a Space press may belong to a button.
fn starts_press(event: &egui::Event) -> bool {
    use egui::Event;
    matches!(
        event,
        Event::PointerButton { pressed: true, .. }
            | Event::Key {
                key: egui::Key::Space,
                pressed: true,
                ..
            }
    ) || reader_click(event)
}

/// A number becomes a text field one pass after its click. Keep the
/// first text and any following action together until it has the keyboard.
/// Split before hit testing, so a later pointer move cannot redirect the click.
fn text_after_click(events: &[egui::Event]) -> Option<usize> {
    let mut batch = events.iter();
    let click = batch.position(|event| {
        matches!(
            event,
            egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: false,
                ..
            }
        ) || reader_click(event)
    })?;
    batch.any(is_text).then_some(click + 1)
}

impl egui::Plugin for WindowEvents {
    fn debug_name(&self) -> &'static str {
        "window events"
    }

    fn input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        self.holding_audio_button = false;
        let committed = std::mem::take(&mut self.commit_pass);
        let drag = matches!(std::mem::take(&mut self.press), FieldPress::StartDrag);
        if drag || !self.after_edit.is_empty() {
            self.after_edit.append(&mut input.events);
            // Keep the pointer down on its original widget for the first
            // slider change, even if a quick release is already queued.
            if drag {
                ctx.request_repaint();
            } else {
                std::mem::swap(&mut self.after_edit, &mut input.events);
            }
        }
        if !input.events.is_empty() {
            let press = ctx
                .memory(Memory::focused)
                .filter(|_| ctx.text_edit_focused())
                .and_then(|field| press_after_edit(&input.events, field))
                // Never postpone the same click twice.
                .filter(|&index| !(committed && index == 0));
            let split = press
                .into_iter()
                .chain(text_after_click(&input.events))
                .min();
            if let Some(index) = split {
                self.commit_pass = index == 0;
                self.after_edit = input.events.split_off(index);
                ctx.request_repaint();
            }
        }
        self.old.replay(&input.events);
    }

    fn output_hook(&mut self, ctx: &Context, output: &mut egui::FullOutput) {
        if std::mem::take(&mut self.keep_open)
            && let Some(viewport) = output.viewport_output.get_mut(&ctx.viewport_id())
        {
            viewport
                .commands
                .retain(|c| *c != egui::ViewportCommand::Close);
        }
    }
}

/// Start a pass on the current audio output. A press queued behind a
/// digit still needs to finish the edit. Keep its automatic preview
/// silent, and retire the buttons it hit before the device changed.
#[must_use]
pub fn silence_old_input(ctx: &Context, replaced: bool) -> bool {
    let (old_count, waiting) = {
        let plugin = ctx.plugin_or_default::<WindowEvents>();
        let mut events = plugin.lock();
        if replaced {
            events.output.revision = events.output.revision.wrapping_add(1);
            events.old.waiting = events.after_edit.len();
        }
        (events.old.replayed, events.old.waiting)
    };
    if old_count != 0 {
        // egui must see the key-down to recognise repeats. Suppress the
        // shortcut only after it has recorded which keys are held.
        ctx.input_mut(|input| {
            for event in input.events.iter_mut().take(old_count) {
                if let egui::Event::Key {
                    key: egui::Key::Space | egui::Key::Enter,
                    repeat,
                    ..
                } = event
                {
                    *repeat = true;
                }
            }
        });
    }
    // A number can commit one pass before a queued screen-reader click.
    replaced || old_count != 0 || waiting != 0
}

/// A pending click or drag still needs a pass after a field commits.
#[must_use]
pub fn press_waiting(ctx: &Context) -> bool {
    !ctx.plugin_or_default::<WindowEvents>()
        .lock()
        .after_edit
        .is_empty()
        || (ctx.drag_started_id().is_some() && ctx.text_edit_focused())
}

/// Stop, Mute and Solo can still change the first beat on release.
/// Holding an unrelated button must not delay a retried Play.
pub fn hold_play_on_press(button: &egui::Response) {
    // egui clears the down flag on any release, even if a fresh press
    // followed it in this frame. In that case check the new hit target.
    if button.is_pointer_button_down_on()
        || (button.enabled()
            && button.contains_pointer()
            && button
                .ctx
                .input(|i| i.pointer.any_released() && i.pointer.primary_pressed()))
    {
        let events = button.ctx.plugin_or_default::<WindowEvents>();
        events.lock().holding_audio_button = true;
    }
}

/// Which sounds must wait while a press finishes an edit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// There is no press to wait for.
    None,
    /// A drag or an unrelated press holds only the automatic preview.
    Held,
    /// A deferred click or a press on Stop, Mute or Solo could change the first beat.
    BeforePlay,
}

impl Press {
    /// Sample before the field gives up the keyboard. A queued press
    /// must reach its control before Play or an automatic preview.
    #[must_use]
    pub fn current(ctx: &Context) -> Self {
        if press_waiting(ctx) {
            Self::BeforePlay
        } else if ctx.input(|i| i.pointer.any_down()) {
            Self::Held
        } else {
            Self::None
        }
    }

    /// After drawing, distinguish a possible Stop, Mute or Solo click
    /// from a drag or a press on a different control.
    #[must_use]
    pub fn after_controls(self, ctx: &Context) -> Self {
        if self != Self::Held
            || !ctx.input(|i| i.pointer.primary_down() && i.pointer.could_any_button_be_click())
        {
            return self;
        }
        let events = ctx.plugin_or_default::<WindowEvents>();
        if events.lock().holding_audio_button {
            Self::BeforePlay
        } else {
            Self::Held
        }
    }

    /// Wait for a possible click, without waiting for a drag to finish.
    #[must_use]
    pub fn holds_play(self) -> bool {
        self == Self::BeforePlay
    }
}

/// Discard commands for the old pattern. Let egui see held transport keys
/// and releases so the next repeat cannot start the new pattern.
pub fn forget_pattern_input(ctx: &Context) {
    let events = ctx.plugin_or_default::<WindowEvents>();
    let mut events = events.lock();
    events.after_edit.retain(|event| {
        matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Space | egui::Key::Enter,
                ..
            } | egui::Event::Key { pressed: false, .. }
                | egui::Event::PointerButton { pressed: false, .. }
        )
    });
    events.commit_pass = false;
    events.press = FieldPress::Idle;
    events.old.waiting = events.after_edit.len();
}

/// Did the click released in this pass start on the current output?
pub(crate) fn current_release(ctx: &Context) -> bool {
    !ctx.plugin_or_default::<WindowEvents>().lock().old.released
}

/// Play and Listen belong to the output the drummer saw. While the
/// window waits to quit only Stop can still act.
#[derive(Clone, Copy, Default)]
pub(crate) struct OutputControls {
    pub revision: u64,
    pub closing: bool,
}

/// Set before drawing either window, including on the first frame after
/// a failed write cancels the close.
pub fn closing(ctx: &Context, closing: bool) {
    ctx.plugin_or_default::<WindowEvents>()
        .lock()
        .output
        .closing = closing;
}

pub(crate) fn output_controls(ctx: &Context) -> OutputControls {
    ctx.plugin_or_default::<WindowEvents>().lock().output
}

/// A menu or shortcut can have issued Close before a worker reported a
/// failure. Only cancel that command. If it reaches the window system,
/// it comes back on the next pass as though Quit had been pressed again.
pub fn keep_error_visible(ctx: &Context) {
    ctx.plugin_or_default::<WindowEvents>().lock().keep_open = true;
}

/// A delayed reader action from behind a question must not act after
/// Cancel. Keep the enabled identity for focus, selection and Undo.
#[must_use]
pub fn editor_id(ui: &Ui, id: Id) -> Id {
    if ui.is_enabled() {
        id
    } else {
        id.with("disabled editor")
    }
}

/// Disable the editor behind a question or a pending save. Lists live in
/// their own areas, and egui's numeric widgets read accessibility actions
/// even while disabled. Leave clicks for the question and transport.
pub fn disable_editor(ui: &mut Ui) {
    use egui::accesskit::Action;
    ui.disable();
    egui::Popup::close_all(ui.ctx());
    ui.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(event, egui::Event::AccessKitActionRequest(request)
                if matches!(request.action, Action::Increment | Action::Decrement | Action::SetValue))
        });
    });
}

/// Takes the keyboard from the control that has it, so that a number that is
/// still being typed, or a knob that the keys are moving, counts in this frame.
/// So does a knob that the mouse still holds, which is let go of.
/// Returns the interrupted control to restore later. Buttons that hand
/// focus to their successor while drawing need no interruption.
pub fn finish_edit(ctx: &Context) -> Option<Id> {
    ctx.stop_dragging();
    let focused = ctx.memory(Memory::focused)?;
    ctx.memory_mut(|memory| {
        let buttons = memory.caches.cache::<VisibleButtons>();
        if buttons.get(&focused).is_some() {
            return None;
        }
        memory.surrender_focus(focused);
        Some(focused)
    })
}

/// Gives the keyboard back to the control that was interrupted, once no question
/// is open. For egui, a question is still in front of it for a frame after that.
pub fn give_keyboard_back(ctx: &Context, interrupted: &mut Option<Id>) {
    if interrupted.is_none() {
        return;
    }
    ctx.memory_mut(|memory| {
        if memory.top_modal_layer().is_none()
            && let Some(control) = interrupted.take()
        {
            memory.request_focus(control);
        }
    });
    ctx.request_repaint();
}

/// Takes the keyboard from a text field when the pointer is pressed outside it,
/// or a screen reader presses something. egui does so for a click, but not when a
/// slider is dragged: the keys would go on writing in the field. Nor for a screen
/// reader: a number that is typed would not count for the Save that it presses.
/// Returns whether it did so.
pub fn leave_field_on_press(ctx: &Context) -> bool {
    let events = ctx.plugin_or_default::<WindowEvents>();
    let pressed = ctx.input(|input| {
        let pressed = input.pointer.any_pressed();
        input.pointer.interact_pos().filter(|_| pressed)
    });
    let field = ctx
        .memory(Memory::focused)
        .filter(|_| ctx.text_edit_focused());
    let Some(field) = field else {
        return false;
    };
    let by_pointer = pressed.is_some_and(|at| {
        let response = ctx.read_response(field);
        !response.is_some_and(|field| field.rect.contains(at))
    });
    // A screen reader has no separate mouse-down. Commit on the pass
    // before its click, after the last character has reached the field.
    let by_reader = !ctx.input(has_input_for_field)
        && matches!(events.lock().after_edit.first(),
                    Some(egui::Event::AccessKitActionRequest(request))
                    if request.action == egui::accesskit::Action::Click
                        && request.target_node != field.accesskit_id());
    let leaves = by_pointer || by_reader;
    if leaves {
        events.lock().press = FieldPress::LeftField;
        ctx.memory_mut(|memory| memory.surrender_focus(field));
    }
    leaves
}

/// Keep the widget egui picked on mouse-down. If the drag ends typing,
/// let the number commit first, even on the slider's own value field.
/// Otherwise the rail overwrites the number before egui can read it.
pub fn slider(ui: &mut Ui, slider: egui::Slider<'_>) -> egui::Response {
    if ui.ctx().drag_started_id().is_none() {
        return ui.add(slider);
    }
    let plugin = ui.ctx().plugin_or_default::<WindowEvents>();
    if !matches!(plugin.lock().press, FieldPress::LeftField) {
        return ui.add(slider);
    }
    // Hide the pointer from the slider after hit testing. The same drag
    // continues on the next pass without a second mouse-down.
    let pointer = ui.input_mut(|input| std::mem::take(&mut input.pointer));
    let response = ui.add(slider);
    ui.input_mut(|input| input.pointer = pointer);
    if response.drag_started() {
        plugin.lock().press = FieldPress::StartDrag;
        ui.ctx().request_repaint();
    }
    response
}

/// Whether what is pressed in this frame is pressed by a key or a screen reader,
/// and not with the mouse.
pub(crate) fn by_key(ctx: &Context) -> bool {
    !ctx.input(|input| input.pointer.any_click())
}

/// Puts the keyboard on the control `id`, as the one that was pressed in this frame
/// goes away; but not if that was pressed with the mouse.
pub fn pass_to(ctx: &Context, id: Id) {
    if by_key(ctx) {
        ctx.memory_mut(|memory| memory.request_focus(id));
    }
}

/// A button can change its click target on every edit. Only the keyboard
/// follows the same action on the same panel while it remains visible.
struct ButtonPlace(Id);
type VisibleButtons = egui::cache::FramePublisher<Id, ButtonPlace>;

/// Hand over before egui checks the next button for Space or Enter.
/// Skip disabled Listen and Save actions: `action_button` gives them a child ID.
pub(crate) fn keep_button_focus(ui: &Ui, place: Id) {
    keep_focus(ui, place, ui.next_auto_id());
}

pub(crate) fn keep_focus(ui: &Ui, place: Id, target: Id) {
    if !ui.is_enabled() {
        return;
    }
    let follows = ui.memory_mut(|memory| {
        let focused = memory.focused();
        let buttons = memory.caches.cache::<VisibleButtons>();
        let previous = focused.filter(|&old| old != target);
        let follows = previous
            .and_then(|id| buttons.get(&id))
            .is_some_and(|p| p.0 == place);
        buttons.set(target, ButtonPlace(place));
        follows
    });
    if follows {
        pass_to(ui.ctx(), target);
    }
}

/// Something that is to happen when a part of the window is drawn the next time,
/// because it cannot be done before: the part is not there yet, or not in its place.
#[derive(Debug, Clone, Copy)]
pub struct Reminder(Id);

impl Reminder {
    /// The reminder of `what` for the part of the window that is `id`.
    #[must_use]
    pub fn new(id: Id, what: &str) -> Self {
        Self(id.with(("reminder", what)))
    }

    /// Leaves it for the next frame, and asks for one.
    pub fn leave(self, ctx: &Context) {
        ctx.data_mut(|data| data.insert_temp(self.0, true));
        ctx.request_repaint();
    }

    /// Whether it was left. That is said once.
    #[must_use]
    pub fn take(self, ctx: &Context) -> bool {
        ctx.data_mut(|data| data.remove_temp::<bool>(self.0))
            .is_some()
    }
}

/// Scrolls the list that `ui` is the inside of, once everything in it is drawn: to
/// `shown`, which something asked to have in sight, or else to the control that
/// the keyboard has just come to.
///
/// What does not fit is shown from its top: left to itself, egui stays where it is
/// when something is cut off at both ends.
///
/// Returns true when the user has taken over from playback.
#[must_use]
pub fn scroll_list(ui: &Ui, shown: Option<Rect>, playing: Option<Rect>) -> bool {
    // Always looked at, so that this control does not count as a new one later.
    let arrived = arrived(ui);
    if let Some(rect) = shown.or(arrived) {
        let fits = rect.height() <= ui.clip_rect().height();
        ui.scroll_to_rect(rect, (!fits).then_some(Align::Min));
        return true;
    }
    let view = ui.clip_rect();
    // A click in the scrollbar track can move the list without a drag.
    let bar = view.right() - ui.spacing().scroll.bar_width;
    if ui.input(|input| {
        let pointer = &input.pointer;
        pointer.interact_pos().is_some_and(|point| {
            view.y_range().contains(point.y)
                && (input.is_scrolling()
                    || pointer.is_decidedly_dragging()
                    || (pointer.any_pressed() && point.x >= bar))
        })
    }) {
        return true;
    }
    if ui.is_enabled()
        && let Some(line) = playing
        && !ui.input(|input| input.pointer.any_down())
    {
        // A tall line can never fit. Leave it at the top once it arrives.
        let tall = line.height() > view.height();
        if line.top() < view.top()
            || (line.bottom() > view.bottom()
                && (!tall || line.top() > view.top() + ui.spacing().item_spacing.y + 1.0))
        {
            ui.scroll_to_rect_animation(
                line,
                Some(Align::Min),
                egui::style::ScrollAnimation::none(),
            );
        }
    }
    false
}

/// The place of the control that the keyboard has just come to, if that is cut off
/// or out of sight. A control that had the keyboard last and has it again is not a
/// new one: Save gives it back like that.
fn arrived(ui: &Ui) -> Option<Rect> {
    let focused = ui.memory(Memory::focused)?;
    let seen = Id::NULL.with("focus seen");
    let before = ui.data_mut(|data| {
        let before = data.get_temp::<Id>(seen);
        data.insert_temp(seen, focused);
        before
    });
    // While the mouse is down, what it holds must not move away under it.
    if Some(focused) == before || ui.input(|input| input.pointer.any_down()) {
        return None;
    }
    // Only what is in a scroll area is ever cut off; a list that is open is in
    // a layer of its own and sees to itself.
    ui.ctx()
        .read_response(focused)
        .filter(|control| control.layer_id == ui.layer_id())
        .filter(|control| !control.interact_rect.contains_rect(control.rect))
        .map(|control| control.rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_only_cancels_the_matching_close_command() {
        use egui::{Plugin, ViewportCommand};
        let mut window = egui_kittest::Harness::new_ui(|_| {});
        window.run();
        assert_eq!(WindowEvents::default().debug_name(), "window events");
        for failed in [true, false] {
            if failed {
                keep_error_visible(&window.ctx);
            }
            window.ctx.send_viewport_cmd(ViewportCommand::Focus);
            window.ctx.send_viewport_cmd(ViewportCommand::Close);
            window.step();
            let sent = |cmd| {
                window
                    .output()
                    .viewport_output
                    .get(&egui::ViewportId::ROOT)
                    .is_some_and(|view| view.commands.contains(&cmd))
            };
            assert!(sent(ViewportCommand::Focus));
            assert_ne!(sent(ViewportCommand::Close), failed);
        }
    }

    #[test]
    fn a_reminder_asks_for_a_frame_and_is_there_once() {
        let mut harness = egui_kittest::Harness::new_ui(|_| {});
        // The first frames of a window ask for more by themselves.
        harness.run();
        let ctx = harness.ctx.clone();
        let part = Id::unique("a part");
        let reminder = Reminder::new(part, "to do something");
        let other = Reminder::new(part, "to do something else");
        assert!(!reminder.take(&ctx));
        assert!(!ctx.has_requested_repaint());
        reminder.leave(&ctx);
        assert!(ctx.has_requested_repaint());
        assert!(!other.take(&ctx));
        assert!(reminder.take(&ctx));
        assert!(!reminder.take(&ctx));
    }
}
