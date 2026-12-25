//! The application: ties the editable [`Model`] to the sound output.

mod closing;
mod documents;
mod exports;
mod playback;
mod redraw;

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use closing::{Confirmation, Then, Window};
use eframe::egui;
use exports::ExportResult;
use playback::{OrderChange, Sounds};

use crate::audio_link::{AudioLink, Command, Layout};
use crate::document::{Opening, SavePoint};
use crate::host::Host;
use crate::menu::{MenuAction, WEBSITE};
use crate::recovery::{self, RecoveryCopy};
use crate::storage;
use crate::ui::{self, Request, Section, TopBarInfo};
use syzygy::history::{Field, Gesture, History};
use syzygy::instrument::shelf::{self, Shelf};
use syzygy::maker_footer::MINE;
use syzygy::model::{
    Model, OverviewCache, RowId, latency_text, realignment_after_play_text, realignment_text,
};
use syzygy::notice::{Notice, Notices, Topic};
use syzygy::seen::SeenPlaces;
use syzygy::sound_library::SoundLibrary;
use syzygy::theme;
use syzygy::widgets::by_key;
use syzygy_audio::Start;

/// After Play or Stop is pressed, the window keeps looking for this long for the audio
/// thread's answer, because it only picks the command up at its next buffer.
const SETTLE_TIME: Duration = Duration::from_millis(250);

/// Whether the tracks line up as they would have from beat 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alignment {
    /// Playing from beat 0 (or stopped): the pattern realigns at its cycle.
    FromStart,
    /// A tempo changed while playing, so a track with its own tempo no longer
    /// sits where it would have from beat 0. The next Play starts over.
    LostUntilPlay,
}

/// The Syzygy window.
pub struct DrumApp {
    /// What the user is editing.
    model: Model,
    /// Which pattern counts as saved and where Save writes.
    save_point: SavePoint,
    /// What can be undone and redone.
    history: History,
    /// The real machine, or a fake one in tests.
    host: Box<dyn Host>,
    /// The sound output and what it was last given.
    audio: AudioLink,
    /// Ready-made sounds, shared between playback and export.
    library: SoundLibrary,
    /// The instruments that any pattern can use.
    shelf: Shelf,
    /// Whether the sounds last built for playback are the ones asked for.
    sounds: Sounds,
    /// The track that is to be heard once, when the audio thread has the
    /// arrangement that the model asks for.
    hear_next: Option<RowId>,
    /// Whether the tracks with their own tempo still line up as from beat 0.
    alignment: Alignment,
    /// What the user is being told.
    notices: Notices,
    /// Until when the window keeps redrawing to see Play or Stop take effect.
    settle_until: Option<Instant>,
    /// When the window is drawn once more after the order of the tracks changed while
    /// playing: by then the audio thread has published its positions in the
    /// new order, which the frame of the change still read in the old one.
    look_again: Option<Instant>,
    /// The order of the tracks changed while playing, and the audio thread has
    /// not accepted the arrangement with it yet. The wait for `look_again`
    /// starts when it does, not before.
    order_changed_while_playing: OrderChange,
    /// Where the native menu bar sends what was chosen, if there is one.
    menu_events: Option<Receiver<MenuAction>>,
    /// What waits for the user's answer about unsaved changes, if the question is on screen.
    confirm: Option<Confirmation>,
    /// The pattern the last session was ended with, without the user having
    /// been asked about it, while the offer to restore it is on screen.
    recovered: Option<Model>,
    /// The copy of unsaved changes that is kept while the app runs.
    copy: RecoveryCopy,
    /// The local snapshot for an ordinary quit, independent of system recovery.
    session_path: Option<PathBuf>,
    /// Whether the window is on its way out, in which case a close request is not asked about again.
    window: Window,
    /// The window title last sent, so it is only sent when it changes.
    title: String,
    /// Where the result of an export that is running arrives.
    export: Option<Receiver<ExportResult>>,
    /// The overview of the pattern, built again only when the pattern changes.
    overview: OverviewCache,
}

impl DrumApp {
    /// Builds the app and tries to open the sound output through `host`.
    ///
    /// When there is no sound output the window still works for editing and
    /// exporting, and says why. It keeps looking for one.
    pub fn new(mut host: Box<dyn Host>) -> Self {
        let folder = host.data_folder();
        let own_file = |name: &str| folder.as_ref().map(|folder| folder.join(name));
        let session_path = own_file(storage::session::FILE_NAME);
        let (shelf, shelf_problem) = Shelf::open(own_file(shelf::FILE_NAME));
        let shelf_warning = shelf_problem.map(|problem| {
            format!("My instruments: {problem}. Move instruments.json aside to keep new ones.")
        });
        let session = session_path
            .as_deref()
            .map_or(Ok(None), storage::session::read);
        let session_warning = session.is_err().then_some(
            "Cannot resume. Move last-session.json aside to let Syzygy keep a new session.",
        );
        let Opening {
            model,
            save_point,
            warning: file_warning,
        } = Opening::from_session(session.unwrap_or_default());
        let audio = AudioLink::new(host.as_mut(), model.bpm);
        let recovery = recovery::prepare(own_file(recovery::FILE_NAME));
        let mut app = Self {
            save_point,
            history: History::new(&model),
            overview: OverviewCache::of(&model),
            model,
            host,
            audio,
            library: SoundLibrary::new(),
            shelf,
            sounds: Sounds::AsChosen,
            hear_next: None,
            alignment: Alignment::FromStart,
            notices: Notices::default(),
            settle_until: None,
            look_again: None,
            order_changed_while_playing: OrderChange::Settled,
            menu_events: None,
            confirm: None,
            recovered: recovery.offer,
            copy: recovery.copy,
            session_path,
            window: Window::Open,
            title: String::new(),
            export: None,
        };
        let warnings = [
            recovery.warning.as_deref(),
            session_warning,
            file_warning.as_deref(),
            shelf_warning.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
        if !warnings.is_empty() {
            // In a place of its own, so that the first thing the user does, such
            // as answering the recovery offer, does not hide it.
            let (now, notice) = (app.host.now(), Notice::error(warnings));
            app.notices.post(Topic::Storage, notice, now);
        }
        app
    }

    /// Listens for what the native menu bar asks for.
    ///
    /// The sender is expected to wake the window after each send, since an idle
    /// window does not redraw by itself.
    #[must_use]
    pub fn with_menu_events(mut self, events: Receiver<MenuAction>) -> Self {
        self.menu_events = Some(events);
        self
    }

    /// Starts playback right away, as `--autoplay` asks.
    ///
    /// This exists so resource use while playing can be measured without
    /// anyone clicking Play.
    #[must_use]
    pub fn with_autoplay(mut self, autoplay: bool) -> Self {
        if autoplay {
            self.toggle_play();
        }
        self
    }

    /// Draws one frame and handles everything it triggers.
    pub fn show(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Only the first time: egui keeps one of a kind.
        ctx.add_plugin(SeenPlaces);
        let now = self.host.now();
        self.audio
            .reconnect_if_needed(self.host.as_mut(), self.model.bpm, now);
        self.collect_export();
        self.retry(Command::Stop, now);
        // Before anything is drawn: a text field reads the keys of this frame as it is drawn.
        let mut requests = self.early_requests(&ctx);
        let left_field = leave_field_on_press(&ctx);
        // What was typed or turned just now counts first: it belongs in the file
        // that is about to be saved, and in the question about unsaved changes.
        let closing = ctx.input(|input| input.viewport().close_requested());
        let field = (closing || !requests.is_empty())
            .then(|| finish_typing(&ctx))
            .flatten();
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ctx.content_rect());
        let before = Layout::of(&self.model);
        self.overview
            .refresh(&before.pattern, before.has_own_tempo());

        let playing = self.audio.playing() == Some(true);
        let position = self.heard_position();
        let latency = latency_text(self.audio.latency());

        let space_pressed = ui.input(space_was_pressed)
            && !ctx.egui_wants_keyboard_input()
            && self.confirm.is_none()
            && self.recovered.is_none();
        let realignment = self.realignment(&before);
        let problem = self.audio.notice().map(Notice::error);
        self.notices.follow(Topic::Output, problem, now);
        self.notices.expire(now);
        let exports = self.exports();
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            &mut self.model.master,
            position.filter(|_| playing).map(|position| position.beats),
            TopBarInfo {
                realignment: &realignment,
                latency: latency.as_deref(),
                notices: &self.notices,
                exports,
                can_undo: self.history.can_undo(),
                can_redo: self.history.can_redo(),
            },
        );
        let tracks = ui::track_list(
            ui,
            &mut self.model,
            &self.shelf,
            position.filter(|_| playing),
            &mut self.overview,
        );

        if let Some(topic) = top_bar.dismissed {
            self.notices.take(topic);
        }

        self.hear_change(tracks.changed);
        self.hear_next = tracks.listen.or(self.hear_next);
        if tracks.listen.is_some() && self.audio.playing().is_none() {
            // Nothing can be heard. The notice says why, unless it was dismissed.
            self.notices.remind(Topic::Output);
        }

        // The buttons, the keys and the menu bar all end up in `perform`.
        if top_bar.play_clicked || space_pressed {
            requests.push(MenuAction::TogglePlay);
        }
        requests.extend(top_bar.file_action);
        // Play waits until this frame's changes are known: a track muted in
        // the same frame as Play must be silent from the first beat. Stop
        // keeps its place, ahead of a file dialog that was asked for after it.
        let (plays, others): (Vec<_>, Vec<_>) = requests
            .into_iter()
            .partition(|action| !playing && *action == MenuAction::TogglePlay);
        for action in others {
            self.perform(action, &ctx, now);
        }
        if let Some(request) = tracks.request {
            self.answer_request(request, &ctx);
        }
        self.handle_close_request(&ctx);
        self.show_questions(&ctx);
        if self.confirm.is_none()
            && let Some(field) = field
        {
            ctx.memory_mut(|memory| memory.request_focus(field));
        }
        self.note_changes(&before, playing, &ctx);
        // What was typed is a step of its own, apart from what the press begins.
        let gesture = if left_field {
            Gesture::Idle
        } else {
            gesture_of(&ctx)
        };
        self.history.observe(&self.model, gesture, self.host.now());
        // A Play that is tried again waits for them as well.
        self.retry(Command::Play, now);
        for action in plays {
            self.perform(action, &ctx, now);
        }
        let refused = self.send_changes();
        self.send_stroke(refused, &ctx);
        // Only now, with everything this frame changed: a close that waited
        // for an export must not miss an edit made in the frame it ended.
        self.close_if_waiting(&ctx);
        self.update_title(&ctx);
        self.keep_copy(now);

        self.schedule_repaint(&ctx, now, playing, position);
    }

    /// Keeps the recovery copy in step with what would be lost. While the offer
    /// to restore is on screen, it is the offer's.
    fn keep_copy(&mut self, now: Instant) {
        if self.recovered.is_none() {
            let wanted = self.save_point.to_recover(&self.model);
            self.copy.keep(wanted.as_deref(), now);
        }
    }

    /// Writes what the next launch starts with. Returns whether a draft that
    /// the user `discarded` the changes of could not be written.
    fn write_session(&self, discarded: bool) -> bool {
        let Some(path) = &self.session_path else {
            return false;
        };
        if self.save_point.path() == Some(path) {
            return false;
        }
        if discarded {
            // Discard leaves the original file alone and detaches the draft.
            return storage::session::write(path, &self.model, None).is_err();
        }
        if let SavePoint::File { path: file, holds } = &self.save_point {
            // Even if recovery is declined, return to this file. Only its
            // saved contents may be used as a fallback if it goes missing.
            let _ = storage::session::write(path, holds, Some(file));
        }
        false
    }

    /// How the pattern of `layout` lines up again, in words, for the top bar.
    fn realignment(&self, layout: &Layout) -> String {
        if self.alignment == Alignment::LostUntilPlay && layout.has_own_tempo() {
            realignment_after_play_text(&layout.pattern)
        } else {
            realignment_text(&layout.pattern)
        }
    }

    /// Takes note of what a change of the model means beyond sending it, after
    /// the frame changed the model from `before`; `playing` says whether it
    /// was playing. What has to be sent needs no note: [`AudioLink`] compares
    /// the model with what it last gave the audio thread.
    ///
    /// When the layout changed (the pattern, the ids of the rows, their own
    /// tempos or the tempo those were converted for: more than the pattern,
    /// and what the overview is drawn from), the window is drawn once more,
    /// because the overview in this frame was drawn from the layout as it was.
    /// When the ids of the rows changed while playing (a move, a removal, an
    /// addition), that is not enough: the audio thread only takes the new
    /// arrangement at its next buffer, and until then publishes the positions
    /// in the old order. This only remembers it
    /// (`order_changed_while_playing`); [`Self::send_changes`] starts the wait
    /// for the one more draw (`look_again`) once the arrangement is accepted.
    fn note_changes(&mut self, before: &Layout, playing: bool, ctx: &egui::Context) {
        let now = Layout::of(&self.model);
        if playing && before.shifts_alignment(&now) {
            self.alignment = Alignment::LostUntilPlay;
        }
        if now != *before {
            ctx.request_repaint();
        }
        // Only a change of which track sits in which slot matters to the
        // positions: an edit of a step leaves every slot as it was.
        if playing && now.ids != before.ids {
            self.order_changed_while_playing = OrderChange::Unsent;
        }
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

    /// Does what a menu item, a button or a key press asked for.
    ///
    /// While a question is on screen (about unsaved changes, or whether to
    /// restore a pattern) only Quit and the project page work: anything else
    /// would change what is being asked about, or act behind the question.
    pub fn perform(&mut self, action: MenuAction, ctx: &egui::Context, now: Instant) {
        let asking = self.confirm.is_some() || self.recovered.is_some();
        if asking && !matches!(action, MenuAction::Quit | MenuAction::OpenWebsite) {
            return;
        }
        match action {
            MenuAction::TogglePlay => {
                self.toggle_play();
                self.settle_until = Some(now + SETTLE_TIME);
            }
            MenuAction::Undo => self.step_back(ctx, now, History::undo),
            MenuAction::Redo => self.step_back(ctx, now, History::redo),
            MenuAction::NewInstrument(start) => self.new_instrument(start, ctx),
            MenuAction::OpenWebsite => ctx.open_url(egui::OpenUrl::new_tab(WEBSITE)),
            MenuAction::Open => self.ask_first(Then::Open, ctx),
            MenuAction::Quit => self.ask_first(Then::Quit, ctx),
            MenuAction::Save => {
                self.save(ctx);
            }
            MenuAction::SaveAs => {
                self.save_as(ctx);
            }
            MenuAction::ExportMidi => self.export_midi(ctx),
            MenuAction::ExportWav => self.export_wav(ctx),
            MenuAction::ExportOverview => self.export_overview(ctx),
        }
    }

    /// Adds a track with a new instrument made from `start`, ready to be changed.
    fn new_instrument(&mut self, start: Start, ctx: &egui::Context) {
        let Some(place) = self.model.add_made(start, &|name| self.shelf.has(name)) else {
            self.tell(Notice::warning(
                "There is no room for another track; make the instrument on one that is there, in its instrument list",
            ));
            return;
        };
        let added = self.model.rows.get(place).map(|row| {
            Section::Instrument.reveal(ctx, row.id);
            row.id
        });
        self.hear_change(added);
        ctx.request_repaint();
    }

    /// Does what the user asked for in the track list and that the list cannot do.
    fn answer_request(&mut self, request: Request, ctx: &egui::Context) {
        let done = match request {
            Request::LoadSound(row) => return self.run_sound_dialog(row),
            Request::NewInstrument(start) => {
                self.new_instrument(start, ctx);
                if by_key(ctx) {
                    // It is there: the list is grey while there is no room.
                    let added = self.model.rows.last().into_iter();
                    added.for_each(|row| ui::focus_handle(ctx, row.id));
                }
                return;
            }
            Request::Shelf(row, choice) => {
                let Some(before) = self.model.made_of(row) else {
                    return;
                };
                choice
                    .carry_out(&mut self.shelf, &before, MINE)
                    .map(|(now, done)| {
                        // Only now: when it is not kept, there is no reason for a new name.
                        self.model.edit_instrument(row, &before, &now);
                        done
                    })
            }
        };
        self.tell(done.map_err(|error| error.to_string()));
    }

    /// Undoes or redoes one step of the pattern, using `step` of the history.
    ///
    /// Nothing happens when there is nothing to undo or redo. Otherwise the
    /// window is drawn again, since it was drawn before the pattern changed.
    fn step_back(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        step: fn(&mut History, &mut Model, Instant) -> bool,
    ) {
        if step(&mut self.history, &mut self.model, now) {
            // What was changed just now sounds as it did, so there is nothing new to hear.
            self.hear_next = None;
            ctx.request_repaint();
        }
    }

    /// Tells the user how the last thing they asked for went.
    fn tell(&mut self, notice: impl Into<Notice>) {
        let now = self.host.now();
        self.notices.post(Topic::Action, notice.into(), now);
    }

    /// What the user was told last about what they asked for, or else about an
    /// export, the files of the app or the sound files.
    #[cfg(test)]
    fn shown(&self) -> Option<&Notice> {
        let topics = [Topic::Action, Topic::Export, Topic::Storage, Topic::Sounds];
        topics
            .into_iter()
            .find_map(|topic| self.notices.about(topic))
    }
}

/// Whether Space was pressed in this frame. The repeats of a held key do not count.
fn space_was_pressed(input: &egui::InputState) -> bool {
    input.events.iter().any(|event| {
        matches!(
            event,
            egui::Event::Key {
                key: egui::Key::Space,
                pressed: true,
                repeat: false,
                ..
            }
        )
    })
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

impl eframe::App for DrumApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    /// An ordinary quit resumes automatically. On a system quit, keep unsaved
    /// edits in recovery and the last saved file behind the recovery offer.
    fn on_exit(&mut self) {
        // Quitting at the recovery question must leave both copies alone.
        if self.recovered.is_some() {
            return;
        }
        let by_system = match &self.window {
            Window::Open => true,
            Window::ClosingAfterExport(agreed) => **agreed != self.model,
            Window::Closing => false,
        };
        // First: there may be little time left.
        if by_system {
            let wanted = self.save_point.to_recover(&self.model);
            self.copy.write_now(wanted.as_deref());
        }
        let discarded = !by_system && self.save_point.has_new_edits(&self.model);
        let only_copy = self.write_session(discarded);
        if !by_system && !only_copy {
            self.copy.write_now(None);
        }
    }
}

#[cfg(test)]
mod closing_tests;

#[cfg(test)]
mod document_tests;

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod export_tests;

#[cfg(test)]
mod hardware_tests;

#[cfg(test)]
mod hearing_tests;

#[cfg(test)]
mod input_tests;

#[cfg(test)]
mod keyboard_tests;

#[cfg(test)]
mod maker_tests;

#[cfg(test)]
mod notice_tests;

#[cfg(test)]
mod playback_tests;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod redraw_tests;

#[cfg(test)]
mod reorder_tests;

#[cfg(test)]
mod replay_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod ui_tests;

#[cfg(test)]
mod window_tests;
