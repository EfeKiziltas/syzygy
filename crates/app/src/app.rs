//! The application: ties the editable [`Model`] to the sound output.

mod closing;
mod documents;
mod exports;
mod input;
mod keeping;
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
use crate::ui::{self, Request, Section, TopBarInfo, TopBarOutput, TrackListOutput};
use syzygy::history::History;
use syzygy::instrument::shelf::{self, Shelf};
use syzygy::model::{
    Model, OverviewCache, Position, RowId, latency_text, realignment_after_play_text,
    realignment_text,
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
    /// The local snapshot of what the next launch starts with, independent of
    /// system recovery; `None` when this run is not to write it.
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
            // The first Syzygy decides what the next launch starts with.
            session_path: session_path.filter(|_| !recovery.is_second),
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
        let mut input = self.read_input(&ctx);
        let before = Layout::of(&self.model);
        self.overview
            .refresh(&before.pattern, before.has_own_tempo());
        let playing = self.audio.playing() == Some(true);
        let position = self.heard_position();
        let problem = self.audio.notice().map(Notice::error);
        self.notices.follow(Topic::Output, problem, now);
        self.notices.expire(now);

        let (top_bar, tracks) = self.draw(ui, &before, position.filter(|_| playing));
        if let Some(topic) = top_bar.dismissed {
            self.notices.take(topic);
        }
        self.hear_tracks(&tracks);

        // The buttons at the top, the keys and the menu bar all end up in `perform`,
        // and what the track list asks for in `answer_request`.
        let mut requests = std::mem::take(&mut input.requests);
        if top_bar.play_clicked || input.space {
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
            && let Some(control) = input.interrupted
        {
            ctx.memory_mut(|memory| memory.request_focus(control));
        }
        self.note_changes(&before, playing, &ctx);
        self.history
            .observe(&self.model, input.gesture(&ctx), self.host.now());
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
        self.keep_copy(&ctx);
        self.schedule_repaint(&ctx, now, playing, position);
    }

    /// Draws the window. `before` is the pattern as this frame found it, and
    /// `position` where it is heard, while it plays.
    fn draw(
        &mut self,
        ui: &mut egui::Ui,
        before: &Layout,
        position: Option<Position>,
    ) -> (TopBarOutput, TrackListOutput) {
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ui.ctx().content_rect());
        let realignment = self.realignment(before);
        let latency = latency_text(self.audio.latency());
        let info = TopBarInfo {
            realignment: &realignment,
            latency: latency.as_deref(),
            exports: self.exports(),
            notices: &self.notices,
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
        };
        let beat = position.map(|position| position.beats);
        let top_bar = ui::top_bar(ui, &mut self.model.bpm, &mut self.model.master, beat, info);
        let tracks = ui::track_list(
            ui,
            &mut self.model,
            &self.shelf,
            position,
            &mut self.overview,
        );
        (top_bar, tracks)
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
            Request::LoadSound(row) => {
                if let Some(place) = self.model.place_of(row) {
                    self.run_sound_dialog(place);
                }
                return;
            }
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
                let place = self.model.place_of(row);
                let made = place.and_then(|place| self.model.made_of(place));
                let Some((place, before)) = place.zip(made) else {
                    return;
                };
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
        let topics = [
            Topic::Action,
            Topic::Export,
            Topic::Copy,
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
