//! The application: ties the editable [`Model`] to the sound output.

mod closing;
mod documents;
mod exports;
mod input;
mod keeping;
mod playback;
mod playback_notes;
mod redraw;

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use closing::{Phase, Then, Window};
use eframe::egui;
use exports::ExportResult;
use playback::Sounds;
use playback_notes::PlaybackNotes;

use crate::audio_link::{AudioLink, Command};
use crate::host::Host;
use crate::menu::{MenuAction, WEBSITE};
use crate::ui::{self, Request, Section, TopBarInfo, TopBarOutput, TrackListOutput};
use syzygy::focus::Press;
use syzygy::notice::{Notice, Notices, Topic};
use syzygy::seen::SeenPlaces;
use syzygy::theme;
use syzygy_audio::Transport;
use syzygy_document::arrangement::Layout;
use syzygy_document::history::History;
use syzygy_document::instrument::kit::{Kit, Preset};
use syzygy_document::instrument::shelf::{self, Shelf};
use syzygy_document::model::{
    Model, OverviewCache, Position, place_text, realignment_after_play_text, realignment_text,
};
use syzygy_document::recovery::{self, RecoveryCopy};
use syzygy_document::save_point::{Opening, SavePoint};
use syzygy_document::settings::{self, Settings, SettingsFile};
use syzygy_document::sound_library::SoundLibrary;
use syzygy_document::storage;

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
    output_text: Option<ui::OutputText>,
    /// Ready-made sounds, shared between playback and export.
    library: SoundLibrary,
    preparation: syzygy::preparation::Preparation,
    /// The instruments that any pattern can use.
    shelf: Shelf,
    /// Whether the sounds last built for playback are the ones asked for.
    sounds: Sounds,
    /// What a later frame has to know of the playback.
    playback: PlaybackNotes,
    /// How the user has set the app, whatever the pattern.
    settings: Settings,
    /// Where that is kept.
    settings_file: SettingsFile,
    /// What the user is being told.
    notices: Notices,
    /// Where the native menu bar sends what was chosen, if there is one.
    menu_events: Option<Receiver<MenuAction>>,
    /// The control that lost the keyboard to a shortcut, the menu bar or a
    /// question, and gets it back when no question is open.
    interrupted: Option<egui::Id>,
    /// The pattern the last session was ended with, without the user having
    /// been asked about it, while the offer to restore it is on screen.
    recovered: Option<Model>,
    /// The copy of unsaved changes that is kept while the app runs.
    copy: RecoveryCopy,
    /// The local snapshot of what the next launch starts with, independent of
    /// system recovery; `None` when this run is not to write it.
    session_path: Option<PathBuf>,
    /// The current question, any request to quit, and the decision to close.
    window: Window,
    /// The window title last sent, so it is only sent when it changes.
    title: String,
    /// Where the result of an export that is running arrives.
    export: Option<syzygy::background::Reply<ExportResult>>,
    /// Opening a different pattern retires delayed edits of the previous one.
    pattern_revision: u64,
    /// Each export retires the buttons that could start it.
    export_revision: u64,
    /// The overview of the pattern, built again only when the pattern changes.
    overview: OverviewCache,
    /// A view choice for this pattern, independent of edits and Undo.
    follow: bool,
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
            format!("My instruments: {problem}. Move instruments.json aside and start Syzygy again to keep new ones.")
        });
        let (settings, settings_file, settings_problem) =
            SettingsFile::open(own_file(settings::FILE_NAME));
        let settings_warning = settings_problem.map(|problem| {
            format!(
                "Settings: {problem}. Move settings.json aside and start Syzygy again, or the metronome will not stay as you set it."
            )
        });
        let session = session_path
            .as_deref()
            .map_or(Ok(None), storage::session::read);
        let session_warning = session.is_err().then_some(
            "Cannot resume. Move last-session.json aside to let Syzygy keep a new session.",
        );
        let recovery = recovery::prepare(own_file(recovery::FILE_NAME));
        // A saved name may since have become a link to the recovery
        // copy. Discard must still return to the last saved pattern.
        let mut snapshot = session.unwrap_or_default();
        if let Some(snapshot) = &mut snapshot {
            snapshot.file = snapshot
                .file
                .take()
                .filter(|path| !recovery.copy.owns(path));
        }
        let Opening {
            model,
            save_point,
            warning: file_warning,
        } = Opening::from_session(snapshot);
        let audio = AudioLink::new(host.as_mut(), model.bpm);
        let mut app = Self {
            save_point,
            history: History::new(&model),
            overview: OverviewCache::of(&model),
            follow: false,
            model,
            host,
            audio,
            output_text: None,
            library: SoundLibrary::new(),
            preparation: syzygy::preparation::Preparation::default(),
            shelf,
            sounds: Sounds::AsChosen,
            playback: PlaybackNotes::default(),
            settings,
            settings_file,
            notices: Notices::default(),
            menu_events: None,
            interrupted: None,
            recovered: recovery.offer,
            copy: recovery.copy,
            // The first Syzygy decides what the next launch starts with.
            session_path: session_path.filter(|_| !recovery.is_second),
            window: Window::default(),
            title: String::new(),
            export: None,
            pattern_revision: 0,
            export_revision: 0,
        };
        let warnings = [
            recovery.warning.as_deref(),
            session_warning,
            file_warning.as_deref(),
            shelf_warning.as_deref(),
            settings_warning.as_deref(),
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
        // eframe calls UI once more for the close that we approved.
        // No new edit, save or export may start on that last pass.
        if self.window.phase == Phase::Closing {
            return;
        }
        let ctx = ui.ctx().clone();
        SeenPlaces::install(&ctx);
        let now = self.host.now();
        let replaced = self.update_output(Some(now));
        let silent = syzygy::focus::silence_old_input(&ctx, replaced);
        let was_exporting = self.export.is_some();
        let export_failed = self.collect_export();
        // A second Stop can arrive while the first is being retried.
        // Accepting the first cannot turn the second into a new Play.
        let accept_toggle = !replaced && !self.audio.stopping();
        self.retry_stop(now);
        let reported = self.audio.transport();
        let shown = reported.map(|state| self.audio.button(state));
        // A text field reads the keys of this frame as it is drawn.
        let can_play = accept_toggle && shown == Some(Command::Play);
        let mut input = self.read_input(&ctx, can_play, replaced, was_exporting);
        let before = Layout::of(&self.model);
        let settings_before = self.settings;
        self.overview.refresh(before.pattern(), &self.model);
        let transport = reported.unwrap_or_default();
        let command = shown.unwrap_or(Command::Play);
        // Retry may see a newer transport and clear the pending Play before
        // the window has drawn the first frame of playback.
        let awaiting_play = self.audio.awaiting_play();
        let position = self.observe_output(transport, now);

        let revision = self.pattern_revision;
        let (top_bar, tracks) = self.draw(ui, &before, command, position.as_ref());
        self.hear_metronome(settings_before);
        if let Some(topic) = top_bar.dismissed {
            self.notices.take(topic);
        }
        self.hear_tracks(&tracks);

        let requests = input
            .requests
            .drain(..)
            .chain((top_bar.play_clicked || input.space).then_some(MenuAction::TogglePlay))
            .chain(top_bar.file_action);
        // Play waits until this frame's changes are known: a track muted in
        // the same frame as Play must be silent from the first beat. Stop
        // keeps its place, ahead of a file dialog that was asked for after it.
        let mut transport_requested = false;
        // A close must see even a track request made in this frame.
        let mut quit = false;
        for action in requests {
            // An earlier Open can already have replaced the pattern on screen.
            if self.pattern_revision != revision && !action.is_global() {
                continue;
            }
            if action == MenuAction::Quit {
                quit = true;
                continue;
            }
            if action == MenuAction::TogglePlay {
                // A Stop for the old device must never become Play on its
                // replacement. The menu and button may send the same press.
                if !accept_toggle || transport_requested {
                    continue;
                }
                transport_requested = true;
                if shown == Some(Command::Play) {
                    continue;
                }
            }
            self.perform_shown(action, shown, &ctx, now);
        }
        if self.pattern_revision == revision
            && let Some(request) = tracks.request
        {
            self.answer_request(request, &ctx);
        }
        // Keep the controls behind the question inactive through this
        // frame's input, even when an export error dismisses the question.
        if export_failed {
            self.window.export_failed();
            syzygy::focus::keep_error_visible(&ctx);
        } else if quit {
            self.perform_shown(MenuAction::Quit, shown, &ctx, now);
        }
        self.interrupted = input.interrupted.or(self.interrupted);
        self.show_questions(&ctx);
        if revision != self.pattern_revision {
            syzygy::focus::forget_pattern_input(&ctx);
        }
        if !self.is_asking() {
            syzygy::focus::give_keyboard_back(&ctx, &mut self.interrupted);
        }
        // All edits are in. The overview and the output must see the same layout.
        let after = self.wanted();
        self.note_changes(&before, after.pattern.playback().tracks.layout(), &ctx);
        self.history
            .observe(&self.model, input.gesture(&ctx), self.host.now());
        // Only now, with everything this frame changed: a close that waited
        // for an export must not miss an edit made in the frame it ended.
        self.close_if_waiting(&ctx, input.field_busy);
        // A deferred click can still cancel Play or mute its first hit.
        let press = input.press.after_controls(&ctx);
        let play = transport_requested
            && shown == Some(Command::Play)
            && self.pattern_revision == revision;
        let delivery = self.deliver_frame(&after, play, press, now);
        if delivery == playback::Delivery::QueueFull && transport == Transport::Stopped {
            // Playback already schedules a frame. A timing edit has no
            // preview to wake a stopped window.
            ctx.request_repaint_after(crate::audio_link::RETRY_INTERVAL);
        }
        if silent && (replaced || tracks.listen.is_none()) {
            // An old edit cannot preview itself. A fresh Listen can arrive
            // in the same pass that finishes the edit on the new device.
            self.playback.hush();
        } else if press == Press::None && delivery != playback::Delivery::Preparing {
            self.send_stroke(delivery == playback::Delivery::QueueFull, &ctx);
        }
        self.update_title(&ctx);
        self.keep_copy(&ctx);
        self.keep_settings(&ctx);
        self.schedule_repaint(&ctx, now, transport, awaiting_play, position.as_ref());
    }

    /// Release a failed device even when hidden. Only try to reconnect
    /// from a visible frame, which can also send the current pattern.
    fn update_output(&mut self, reconnect_at: Option<Instant>) -> bool {
        let had_tracks = self.audio.accepted_tracks().is_some();
        let replaced = if let Some(now) = reconnect_at {
            self.audio
                .reconnect_if_needed(self.host.as_mut(), self.model.bpm, now)
        } else {
            self.audio.release_failed_output();
            false
        };
        if replaced || self.audio.searching() {
            self.playback.hush();
        }
        if had_tracks && self.audio.accepted_tracks().is_none() {
            self.library.retain_used(&self.model.rows);
        }
        replaced
    }

    /// Follow the last audible reading and any device notice before drawing.
    fn observe_output(&mut self, transport: Transport, now: Instant) -> Option<Position> {
        let running = transport != Transport::Stopped;
        let position = if running { self.heard_position() } else { None };
        if let Some(reading) = &position {
            self.playback.observed(reading);
        }
        let problem = self.audio.notice().map(Notice::error);
        self.notices.follow(Topic::Output, problem, now);
        self.notices.expire(now);
        position
    }

    /// Draws the window. `before` is the pattern as this frame found it, and
    /// `position` where it is heard, while it plays or counts in.
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        before: &Layout,
        command: Command,
        position: Option<&Position>,
    ) -> (TopBarOutput, TrackListOutput) {
        if self.is_asking() {
            syzygy::focus::disable_editor(ui);
        }
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ui.ctx().content_rect());
        let realignment = self.realignment(before, position.is_some());
        ui::OutputText::refresh(&mut self.output_text, self.audio.output_info());
        // Turning the metronome off changes the default bar for the overview.
        // Clicks still on their way to the speakers keep their count.
        let place =
            position.map(|position| place_text(position, self.settings.metronome.beats_per_bar));
        let info = TopBarInfo {
            pattern_revision: self.pattern_revision,
            command,
            place: place.as_deref(),
            realignment: &realignment,
            limbs: self.overview.limb_notice(),
            output: self.output_text.as_ref(),
            exports: self.exports(),
            notices: &self.notices,
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
        };
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            &mut self.model.swing,
            &mut self.model.master,
            &mut self.settings.metronome,
            info,
        );
        let tracks = ui::track_list(
            ui,
            &mut self.model,
            &self.shelf,
            position.filter(|position| !position.is_counting_in()),
            &mut self.overview,
            self.pattern_revision,
            &mut self.follow,
        );
        (top_bar, tracks)
    }

    /// How the pattern of `layout` lines up again, in words, for the top bar.
    fn realignment(&self, layout: &Layout, running: bool) -> String {
        // The last independent track can still be heard while its rejoin waits.
        if self.playback.has_lost_alignment() && (running || layout.has_own_tempo()) {
            realignment_after_play_text(layout.pattern())
        } else {
            realignment_text(layout.pattern(), self.settings.metronome.bar())
        }
    }

    /// Takes note of what a change of the model means beyond sending it, after
    /// the frame changed the model from `before`, and `transport` is what the
    /// audio thread was doing. What has to be sent needs no note: [`AudioLink`] compares
    /// the model with what it last gave the audio thread.
    ///
    /// When the layout changed (the pattern, the ids of the rows, their own
    /// tempos or the tempo those were converted for: more than the pattern,
    /// and what the overview is drawn from), the window is drawn once more,
    /// because the overview in this frame was drawn from the layout as it was.
    fn note_changes(&self, before: &Layout, after: &Layout, ctx: &egui::Context) {
        if after != before || !self.overview.same_limbs(&self.model) {
            ctx.request_repaint();
        }
    }

    /// Does what a menu item, a button or a key press asked for. Keep the
    /// command on the button even if the device reports a change meanwhile.
    ///
    /// While a question is on screen (about unsaved changes, or whether to
    /// restore a pattern) only Quit and the project page work: anything else
    /// would change what is being asked about, or act behind the question.
    fn perform_shown(
        &mut self,
        action: MenuAction,
        command: Option<Command>,
        ctx: &egui::Context,
        now: Instant,
    ) {
        if self.is_asking() && !action.is_global() {
            return;
        }
        match action {
            MenuAction::TogglePlay => {
                self.press_transport(command);
                self.playback.expect_transport_update(now);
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
            MenuAction::Export(format) => self.request_export(format, ctx),
        }
    }

    /// Adds a track with a new instrument made from `start`, ready to be changed.
    fn new_instrument(&mut self, start: Preset, ctx: &egui::Context) {
        let Some(place) = self
            .model
            .add_made(Kit::shipped(), start, &|name| self.shelf.has(name))
        else {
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
            Request::LoadSound(target) => {
                if let Some(place) = target.wav_place_in(&self.model) {
                    self.run_sound_dialog(place);
                }
                return;
            }
            Request::NewInstrument(start) => {
                self.new_instrument(start, ctx);
                // It is there: the list is grey while there is no room.
                let added = self.model.rows.last().into_iter();
                added.for_each(|row| ui::pass_to_handle(ctx, row.id));
                return;
            }
            Request::Shelf(row, before, choice) => {
                let Some(place) = self.model.place_of(row) else {
                    return;
                };
                // Undo can put a different instrument on the very same track.
                if self
                    .model
                    .made_of(place)
                    .is_none_or(|current| !std::sync::Arc::ptr_eq(&current, &before))
                {
                    self.tell(Notice::warning(
                        "The track changed. Your list of instruments is unchanged.",
                    ));
                    return;
                }
                choice
                    .carry_out(&mut self.shelf, &before)
                    .map(|(now, done)| {
                        // Only now: when it is not kept, there is no reason for a new name.
                        self.model.edit_instrument(place, &before, &now);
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
            self.playback.hush();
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
        let topics = [
            Topic::Action,
            Topic::Export,
            Topic::Copy,
            Topic::Settings,
            Topic::Storage,
            Topic::Sounds,
        ];
        topics
            .into_iter()
            .find_map(|topic| self.notices.about(topic))
    }
}

impl eframe::App for DrumApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }

    /// Runs before every frame, and alone while the window is hidden.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.update_output(None);
        if self.window.phase != Phase::Closing && syzygy::focus::hold_close(ctx) {
            self.window.request_quit();
        }
        if matches!(self.window.phase, Phase::AfterExport(_))
            && let Some(reply) = &mut self.export
        {
            reply.show_when_ready(ctx);
        }
        // Minimise can consume the only wake from synthesis. Finish the
        // latest groove here, but never start a preview on return or get
        // ahead of a visible frame's Stop, mute or pending close.
        if ctx.input(|i| i.viewport().visible() == Some(false)) {
            let now = self.host.now();
            self.retry_stop(now);
            self.playback.hush();
            if self.window.phase == Phase::Editing && self.window.deferred.is_empty() {
                let delivery = self.deliver_frame(&self.wanted(), false, Press::current(ctx), now);
                if delivery == playback::Delivery::QueueFull {
                    ctx.request_repaint_after(crate::audio_link::RETRY_INTERVAL);
                }
            }
            if let Some(wait) = self.audio.retry_wait(now) {
                ctx.request_repaint_after(wait);
            }
        }
        self.keep_copy(ctx);
    }

    fn on_exit(&mut self) {
        self.keep_for_next_launch();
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
mod metronome_tests;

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

#[cfg(test)]
mod synthesis_tests;
