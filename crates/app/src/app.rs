//! The application: ties the editable [`Model`] to the sound output.

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use syzygy_audio::{Arrangement, ArrangementError, SoundSet};
use syzygy_engine::Beats;
use syzygy_export::{
    ExportError, HEADER_HEIGHT, export_span, write_midi, write_overview_svg, write_wav,
};

use crate::audio_link::{AudioLink, Command, Layout, RECONNECT_INTERVAL, RETRY_INTERVAL, Snapshot};
use crate::document::SavePoint;
use crate::host::{FileRequest, Host, suggestion};
use crate::menu::{MenuAction, WEBSITE};
use crate::recovery;
use crate::storage;
use crate::ui::{self, Exports, Request, Status, TopBarInfo};
use syzygy::files::{display_name, display_stem, write_atomically_with};
use syzygy::history::{Field, Gesture, History};
use syzygy::instrument::shelf::Shelf;
use syzygy::model::{
    Model, OverviewCache, OverviewState, Position, SoundChoice, latency_text, mixed_number,
    overview_sheet, realignment_after_play_text, realignment_text, seconds_until_visible_change,
    unit,
};
use syzygy::sound_library::SoundLibrary;
use syzygy::theme::{self, Paint};

/// The sample rate of exported WAV files, in frames per second.
const EXPORT_SAMPLE_RATE: u32 = 48_000;
/// The width of the page of an exported overview, in SVG units.
const OVERVIEW_FILE_WIDTH: f32 = 1000.0;
/// The window is never drawn more often than this while playing: 60 frames a second.
///
/// Without a cap the window would redraw as fast as the machine allows
/// whenever the display does not pace it (hidden, covered or on another screen).
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// The longest the window waits between draws while playing, in case the next change is unknown.
const MAX_WAIT: Duration = Duration::from_millis(250);
/// After Play or Stop is pressed, the window keeps looking for this long for the audio
/// thread's answer, because it only picks the command up at its next buffer.
const SETTLE_TIME: Duration = Duration::from_millis(250);
/// What the user asked for that waits for an answer about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    /// Open another pattern.
    Open,
    /// Close the window.
    Quit,
}

/// What the unsaved-changes dialog is asking about.
#[derive(Clone, Copy)]
struct Confirmation {
    then: Then,
    /// Only Quit can keep a draft for the next launch.
    discard_hint: Option<&'static str>,
}

/// The user's answer to the question about unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// Save, then do what was asked.
    Save,
    /// Continue without writing to the pattern file.
    Discard,
    /// Do nothing.
    Cancel,
}

/// The user's answer to the offer to bring back a pattern from the last session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    /// Use the pattern.
    Restore,
    /// Forget the pattern.
    Discard,
}

/// The outcome of an export that ran on another thread: the status text, or the problem.
type ExportResult = Result<String, String>;

/// Wakes the window when it is dropped, which an export does when it ends,
/// whether it finished or the thread stopped on the way.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

/// Whether a change of the order of the tracks is still on its way to the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrderChange {
    /// Nothing is waiting for the audio thread.
    Settled,
    /// The order of the tracks changed while playing, and the audio thread has
    /// not accepted the arrangement with it yet.
    Unsent,
}

/// Whether the tracks line up as they would have from beat 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alignment {
    /// Playing from beat 0 (or stopped): the pattern realigns at its cycle.
    FromStart,
    /// A tempo changed while playing, so a track with its own tempo no longer
    /// sits where it would have from beat 0. The next Play starts over.
    LostUntilPlay,
}

/// How the window is being used right now, which says when it must be drawn again.
#[derive(Debug, Clone, Copy)]
struct Activity {
    /// The sound output is playing.
    playing: bool,
    /// Play or Stop was pressed a moment ago and the audio thread has not answered yet.
    settling: bool,
    /// There is no sound output and a new one is being looked for.
    searching: bool,
    /// A Play or Stop is waiting to be sent again, and how long until then.
    retrying: Option<Duration>,
    /// Where playback is, as heard, while there is an output.
    position: Option<Position>,
    /// How often the audio thread publishes its position.
    buffer: Duration,
    /// How long until the window must be drawn once more, after the order of
    /// the tracks changed while playing; `None` if no such look is waiting.
    look_again: Option<Duration>,
}

/// Where the sentence in the top bar comes from, which says what may replace it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The result of opening, saving, exporting or recovering.
    Files,
    /// What playback says about a sound file that could not be loaded.
    Sounds,
}

/// Why an arrangement does not sound as the pattern asks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Problem {
    /// The sound file that could not be loaded; `None` when the pattern
    /// itself could not be played. Two files of the same name read the same
    /// in `text`, and this tells them apart.
    file: Option<PathBuf>,
    /// What is wrong, as part of a sentence.
    text: String,
}

/// Whether the sounds last built for playback are the ones the tracks ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sounds {
    /// Every track has the sound it asks for.
    AsChosen,
    /// A default sound stands in for a file that could not be loaded. Holds
    /// what was wrong, to tell whether the next arrangement has the same to say.
    StandIn(Vec<Problem>),
}

/// Which tracks need the sound they ask for when an arrangement is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    /// Every track, as playback does: a mute can be taken off at any moment.
    EveryTrack,
    /// Only the tracks that are heard, as a WAV export does.
    HeardTracks,
}

/// Whether the window is still in use or is being closed for good.
#[derive(Debug, Clone, PartialEq)]
enum Window {
    /// In use: closing it asks about unsaved changes first.
    Open,
    /// The user asked to close while an export was running. The window closes
    /// when the export ends. Holds the pattern as it was then, so that later
    /// changes are asked about.
    ClosingAfterExport(Box<Model>),
    /// Closing, with the user's say already had.
    Closing,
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
    /// Whether the tracks with their own tempo still line up as from beat 0.
    alignment: Alignment,
    /// The sentence for the top bar, if there is one, and where it comes from.
    status: Option<(Source, Status)>,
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
    /// Where this session reads, removes and writes its recovery copy, chosen
    /// at startup; `None` when there is nowhere it may write one.
    recovery_path: Option<PathBuf>,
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
        let recovery_path = host.recovery_file();
        let session_path = recovery_path
            .as_ref()
            .map(|path| path.with_file_name("last-session.json"));
        let shelf_path = recovery_path
            .as_ref()
            .map(|path| path.with_file_name("instruments.json"));
        let (shelf, shelf_problem) = Shelf::open(shelf_path);
        let shelf_warning = shelf_problem.map(|problem| {
            format!("My instruments: {problem}. Move instruments.json aside to keep new ones.")
        });
        let session = session_path
            .as_deref()
            .map_or(Ok(None), storage::session::read);
        let session_warning = session.is_err().then_some(
            "Cannot resume. Move last-session.json aside to let Syzygy keep a new session.",
        );
        let (model, save_point) = SavePoint::start(session.unwrap_or_default());
        let audio = AudioLink::new(host.as_mut(), model.bpm);
        let recovery = recovery::prepare(recovery_path);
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
            alignment: Alignment::FromStart,
            status: None,
            settle_until: None,
            look_again: None,
            order_changed_while_playing: OrderChange::Settled,
            menu_events: None,
            confirm: None,
            recovered: recovery.offer,
            recovery_path: recovery.path,
            session_path,
            window: Window::Open,
            title: String::new(),
            export: None,
        };
        let warnings = [recovery.warning, session_warning, shelf_warning.as_deref()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        if !warnings.is_empty() {
            app.set_status(Err(warnings));
        }
        app
    }

    /// Shows the question that is open, if any, and acts on an answer to it:
    /// what to do with changes that are not saved, or with a recovered pattern.
    fn show_questions(&mut self, ctx: &egui::Context) {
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
        let now = self.host.now();
        self.audio
            .reconnect_if_needed(self.host.as_mut(), self.model.bpm, now);
        self.collect_export();
        self.retry(Command::Stop, now);
        self.handle_close_request(&ctx);
        // Before anything is drawn: a text field reads the keys of this frame as it is drawn.
        let mut requests = self.early_requests(&ctx);
        theme::paint_backdrop(ui.painter(), theme::theme_of(ui), ctx.content_rect());
        let before = Layout::of(&self.model);
        self.overview
            .refresh(&before.pattern, before.has_own_tempo());

        let playing = self.audio.playing() == Some(true);
        let position = self.heard_position();
        let latency = latency_text(self.audio.latency());
        let buffer = self.audio.buffer_duration();

        let space_pressed = ui.input(space_was_pressed)
            && !ctx.egui_wants_keyboard_input()
            && self.confirm.is_none()
            && self.recovered.is_none();
        let realignment = self.realignment(&before);
        let notice = self.audio.notice();
        let exports = self.exports();
        let top_bar = ui::top_bar(
            ui,
            &mut self.model.bpm,
            &mut self.model.master,
            position.filter(|_| playing).map(|position| position.beats),
            TopBarInfo {
                realignment: &realignment,
                latency: latency.as_deref(),
                audio_notice: notice.as_deref(),
                status: self.status.as_ref().map(|(_, status)| status),
                exports,
                can_undo: self.history.can_undo(),
                can_redo: self.history.can_redo(),
            },
        );
        let request = ui::track_list(
            ui,
            &mut self.model,
            &self.shelf,
            position.filter(|_| playing),
            &mut self.overview,
        );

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
        if let Some(request) = request {
            self.answer_request(request);
        }
        self.show_questions(&ctx);
        self.note_changes(&before, playing, &ctx);
        self.history
            .observe(&self.model, gesture_of(&ctx), self.host.now());
        // A Play that is tried again waits for them as well.
        self.retry(Command::Play, now);
        for action in plays {
            self.perform(action, &ctx, now);
        }
        self.send_changes();
        // Only now, with everything this frame changed: a close that waited
        // for an export must not miss an edit made in the frame it ended.
        self.close_if_waiting(&ctx);
        self.update_title(&ctx);

        let activity = Activity {
            playing,
            settling: false,
            searching: self.audio.searching(),
            retrying: self.audio.retry_wait(now),
            position,
            buffer,
            look_again: None,
        };
        self.schedule_repaint(&ctx, now, activity);
    }

    /// Which export buttons can be pressed: none while a file is being written.
    fn exports(&self) -> Exports {
        if self.export.is_some() {
            Exports::Busy
        } else {
            Exports::Ready {
                overview_shown: self.overview.state().overview().is_some(),
            }
        }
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

    /// Where playback is in what is being heard: the position the audio thread
    /// published for the master and for every track, one output latency ago.
    /// `None` without an output that works.
    fn heard_position(&self) -> Option<Position> {
        let rendered = self.audio.rendered_position()?;
        Some(self.audio.latency().map_or(rendered, |latency| {
            rendered.delayed(latency, self.model.bpm, &self.model.rows)
        }))
    }

    /// Asks egui to draw the window again when it can look different, if ever.
    fn schedule_repaint(&mut self, ctx: &egui::Context, now: Instant, activity: Activity) {
        let settling = self.settle_until.is_some_and(|until| now < until);
        if !settling {
            self.settle_until = None;
        }
        let looking = self.look_again.filter(|at| now < *at);
        if looking.is_none() {
            self.look_again = None;
        }
        if let Some(wait) = self.repaint_wait(Activity {
            settling,
            look_again: looking.map(|at| at.saturating_duration_since(now)),
            ..activity
        }) {
            ctx.request_repaint_after(wait);
        }
    }

    /// How long until the window must be drawn again, or `None` if it can wait for input.
    ///
    /// While playing that is when a playhead square or the beat readout moves
    /// on, but never sooner than [`FRAME_INTERVAL`] and never later than
    /// [`MAX_WAIT`]. The audio thread publishes its position once per buffer,
    /// so the move only shows from the first buffer after it: the wake-up is
    /// one buffer later, which draws one frame for one move, where waking at
    /// the predicted moment would often find the old position and need a second
    /// look. After the order of the tracks changed, the wait is cut short to the
    /// one more draw due then (`look_again`), which reads the positions in the
    /// new order and which counts from when the audio accepted that order. So
    /// it is to the moment a Play or Stop that the audio thread did not take
    /// is sent again (`retrying`). While `settling` after Play or Stop it is
    /// every frame interval.
    /// While there is no sound output it is [`RECONNECT_INTERVAL`], to try a
    /// new one. Standing still, nothing is scheduled: input and file actions
    /// wake the window by themselves.
    fn repaint_wait(&self, activity: Activity) -> Option<Duration> {
        if activity.playing {
            let wait = activity
                .position
                .and_then(|position| {
                    seconds_until_visible_change(position, &self.model.rows, self.model.bpm)
                })
                .and_then(|seconds| Duration::try_from_secs_f64(seconds).ok())
                .map_or(MAX_WAIT, |wait| wait.saturating_add(activity.buffer));
            let wait = activity.look_again.map_or(wait, |look| wait.min(look));
            // A Stop that waits to be sent again is not kept waiting for the
            // next thing to draw.
            let wait = activity.retrying.map_or(wait, |retry| wait.min(retry));
            Some(wait.clamp(FRAME_INTERVAL, MAX_WAIT))
        } else if activity.settling {
            Some(FRAME_INTERVAL)
        } else if let Some(wait) = activity.retrying {
            Some(wait.max(FRAME_INTERVAL))
        } else if activity.searching {
            Some(RECONNECT_INTERVAL)
        } else {
            None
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
            MenuAction::NewInstrument => self.new_instrument(ctx),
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

    /// Adds a track with an instrument of its own, ready to be changed.
    fn new_instrument(&mut self, ctx: &egui::Context) {
        let Some(row) = self.model.add_row() else {
            self.set_status(Err(
                "There is no room for another track; make an instrument in the list of one that is there".to_owned(),
            ));
            return;
        };
        self.model
            .make_instrument(row, &|name| self.shelf.has(name));
        // It is there: it was just added. (Not an `if let`: its else would be a
        // line that no test can reach.)
        let added = self.model.rows.get(row).into_iter();
        added.for_each(|row| ui::open_maker(ctx, row.id, true));
        ctx.request_repaint();
    }

    /// Does what the user asked for in the track list and what is about files.
    fn answer_request(&mut self, request: Request) {
        let (result, done) = match request {
            Request::LoadSound(row) => return self.run_sound_dialog(row),
            Request::Keep(made) => {
                let done = format!("{} is in my instruments", made.name);
                (self.shelf.keep(made), done)
            }
            Request::Forget(made) => {
                let done = format!("{} is no longer in my instruments", made.name);
                (self.shelf.forget(&made), done)
            }
        };
        self.set_status(result.map(|()| done).map_err(|error| error.to_string()));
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
            ctx.request_repaint();
        }
    }

    /// A draft needs a file even if it matches the starter groove. A named
    /// pattern counts as edited while a notation field has unfinished text.
    fn is_edited(&self) -> bool {
        self.save_point.is_edited(&self.model)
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
            self.save_point.path() != Some(path) && storage::session::read(path).is_ok()
        }) {
            "If you discard, Syzygy will try to reopen this draft as Untitled."
        } else {
            "Session storage is unavailable. Discarding will lose these changes."
        }
    }

    /// The action waiting for an answer to the unsaved-changes dialog.
    #[cfg(test)]
    fn pending_action(&self) -> Option<Then> {
        self.confirm.map(|question| question.then)
    }

    /// The name of the current file, or "Untitled".
    fn file_label(&self) -> String {
        self.save_point
            .path()
            .map_or_else(|| "Untitled".to_owned(), file_name)
    }

    /// The name of the file the pattern is in, without its extension, for the
    /// title of an exported overview; "Untitled" before it has a file.
    fn file_stem(&self) -> String {
        self.save_point
            .path()
            .map_or_else(|| "Untitled".to_owned(), display_stem)
    }

    /// The text for the window's title bar: the file, whether it was edited, and the app.
    fn window_title(&self) -> String {
        let edited = if self.is_edited() { " (edited)" } else { "" };
        format!("{}{edited} — Syzygy", self.file_label())
    }

    /// Sends the window title if it changed.
    fn update_title(&mut self, ctx: &egui::Context) {
        let title = self.window_title();
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    /// Does `then` now, or first asks what to do about the unsaved changes there are.
    fn ask_first(&mut self, then: Then, ctx: &egui::Context) {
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
        self.set_status(Ok("Closing when the export has finished…".to_owned()));
        ctx.request_repaint();
    }

    /// Acts on the answer to the offer to bring back the pattern of the last session.
    ///
    /// Either way the copy is deleted. A restored pattern belongs to no file
    /// and counts as edited, so closing the window asks about it.
    fn settle_offer(&mut self, offer: Offer) {
        if let Some(path) = &self.recovery_path {
            recovery::remove(path);
        }
        let recovered = self.recovered.take();
        if offer == Offer::Restore
            && let Some(model) = recovered
        {
            self.history.reset(&model);
            self.model = model;
            self.save_point = SavePoint::Recovered;
            self.audio.forget_everything();
            self.set_status(Ok("Restored the pattern that was not saved".to_owned()));
        }
    }

    /// Acts on the answer to the question about unsaved changes.
    fn answer(&mut self, answer: Answer, ctx: &egui::Context) {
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

    /// Adds to the status of a save that left invalid text out why `then` did not follow.
    fn hold_back(&mut self, then: Then) {
        let why = match then {
            Then::Open => "Not opening another pattern: correct or discard that text",
            Then::Quit => "Not closing: correct or discard that text",
        };
        let saved = self.status.take().map(|(_, status)| status.text);
        self.set_status(Ok(format!("{}. {why}", saved.unwrap_or_default())));
    }

    /// Keeps a close request from closing a window with unsaved changes or with
    /// an export running: the question is asked first, then the export is
    /// waited for. A close the app sent itself goes through.
    fn handle_close_request(&mut self, ctx: &egui::Context) {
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

    /// Asks for a file with a native dialog; `None` if it is cancelled.
    ///
    /// Either way the window is drawn again, to show what the answer changed.
    fn pick(&mut self, ctx: &egui::Context, request: FileRequest) -> Option<PathBuf> {
        let path = self.ask_for_file(request);
        ctx.request_repaint();
        path
    }

    /// Shows the dialog for `request`, proposing a name and folder after the open file.
    fn ask_for_file(&mut self, request: FileRequest) -> Option<PathBuf> {
        let proposed = suggestion(request, self.save_point.path());
        self.host.pick_file(request, &proposed)
    }

    /// Asks for a WAV file with a native dialog and gives it to `row`.
    ///
    /// Nothing happens if the dialog is cancelled. The work itself is in
    /// [`set_custom_sound`](Self::set_custom_sound), which needs no dialog.
    fn run_sound_dialog(&mut self, row: usize) {
        if let Some(path) = self.ask_for_file(FileRequest::LoadSound) {
            self.set_custom_sound(row, path);
        }
    }

    /// Makes `row` play the WAV file at `path`.
    ///
    /// A file that is new to the pattern is not read here: that happens when
    /// the arrangement is built, where a problem falls back to the built-in
    /// sound and is reported in the status line.
    fn set_custom_sound(&mut self, row: usize, path: PathBuf) {
        // Picking a file again usually means it changed, so it is read
        // afresh. If it is the same, its sound keeps its buffer, and what is
        // ringing on any track that uses it rings on.
        self.library.reread(&path);
        self.model.set_sound(row, SoundChoice::Custom(path));
        // The same file picked again leaves the model as it was, although
        // what is in the file may have changed.
        self.audio.forget_arrangement();
    }

    /// Replaces the model with the pattern in the file at `path` and tells the status line.
    ///
    /// On failure the current model is left as it was.
    fn open_from(&mut self, path: &Path) {
        match storage::load(path) {
            Ok(model) => {
                self.save_point = SavePoint::in_file(path.to_owned(), &model);
                self.history.reset(&model);
                self.model = model;
                // A sound file of this pattern replaced since it was read is read again.
                self.library.retain_used(&self.model.rows);
                self.library.reread_changed();
                // The audio thread is given an opened pattern whole, even one
                // that equals what it has: its sound files may have changed.
                self.audio.forget_everything();
                self.set_status(Ok(format!("Opened {}", file_name(path))));
            }
            Err(error) => {
                self.set_status(Err(format!("Could not open {}: {error}", file_name(path))));
            }
        }
    }

    /// Saves to the current file, or asks where to when there is none.
    /// Returns whether the pattern was saved.
    fn save(&mut self, ctx: &egui::Context) -> bool {
        match self.save_point.path().map(Path::to_owned) {
            Some(path) => self.save_to(&path),
            None => self.save_as(ctx),
        }
    }

    /// Asks where to save and saves there. Returns whether the pattern was saved.
    fn save_as(&mut self, ctx: &egui::Context) -> bool {
        self.pick(ctx, FileRequest::SavePattern)
            .is_some_and(|path| self.save_to(&path))
    }

    /// Writes the model to the file at `path` and tells the status line.
    /// Returns whether it worked, in which case this is now the current file.
    fn save_to(&mut self, path: &Path) -> bool {
        let result = storage::save(path, &self.model);
        let saved = result.is_ok();
        if saved {
            self.save_point = SavePoint::in_file(path.to_owned(), &self.model);
        }
        self.set_status(match result {
            Ok(()) => Ok(saved_text(path, &self.model.invalid_notation_rows())),
            Err(error) => Err(format!("Could not save {}: {error}", file_name(path))),
        });
        saved
    }

    /// Asks where to export a MIDI file and starts writing it.
    fn export_midi(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let Some(path) = self.pick(ctx, FileRequest::ExportMidi) else {
            return;
        };
        // The whole pattern sets how long the file is, so the MIDI file is as
        // long as the WAV file; only the tracks that are heard have notes.
        let span = export_span(&self.model.pattern());
        let (pattern, tempo) = (self.model.audible_pattern(), self.model.bpm);
        if self.refuse_silent_export(&path) {
            return;
        }
        self.start_export(ctx, path, Some(span), move |out| {
            write_midi(out, &pattern, tempo, span)
        });
    }

    /// Asks where to export a WAV file and starts writing it.
    ///
    /// The sounds are the ones the tracks play, made at the export's own sample rate.
    /// A sound that cannot be loaded stops the export, so a file is never
    /// written with a sound the user did not choose. Tracks that are not heard
    /// need no sound file. A file replaced since it was read is read again, for
    /// the export and for playback, so that both sound the same.
    fn export_wav(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let Some(path) = self.pick(ctx, FileRequest::ExportWav) else {
            return;
        };
        if self.refuse_silent_export(&path) {
            return;
        }
        let (master, tempo) = (self.model.master.to_settings(), self.model.bpm);
        // Only a file that sounds different now, or one that could not be
        // loaded and may be back, is news for playback: the same sound keeps
        // its buffer, and what is ringing rings on.
        // Nothing asked playback about its sounds, so what it has to say
        // about them is news only if it differs from the last time.
        if self.library.reread_changed() {
            self.audio.resend_arrangement();
        }
        let (arrangement, problems) =
            self.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::HeardTracks);
        if let Some(problem) = problems.first() {
            // Playback takes a changed file first, so that what it says about
            // it does not hide why nothing was exported.
            self.send_changes();
            let text = format!("Could not export {}: {}", file_name(&path), problem.text);
            self.set_status(Err(text));
            return;
        }
        let span = export_span(&self.model.pattern());
        self.start_export(ctx, path, Some(span), move |out| {
            write_wav(out, &arrangement, tempo, span, EXPORT_SAMPLE_RATE, master)
        });
    }

    /// Refuses to write `path` when there are tracks but none is heard, and
    /// says so. Returns whether it did.
    fn refuse_silent_export(&mut self, path: &Path) -> bool {
        let tracks = self.model.rows.len();
        let silent = tracks > 0 && !(0..tracks).any(|index| self.model.is_audible(index));
        if silent {
            let text = format!(
                "Could not export {}: every track is muted or not soloed",
                file_name(path)
            );
            self.set_status(Err(text));
        }
        silent
    }

    /// Asks where to export the overview as an SVG file and starts writing it.
    ///
    /// The file has a page of a fixed width, the file's name as its title, and
    /// the tempo and the length of the cycle under it. When the overview is
    /// not shown, nothing is asked and the status says why.
    fn export_overview(&mut self, ctx: &egui::Context) {
        if self.export.is_some() {
            return;
        }
        let state = OverviewState::of(&self.model);
        let OverviewState::Shown(overview) = state else {
            let text = format!(
                "Could not export the overview: {}",
                state.reason().unwrap_or_default()
            );
            self.set_status(Err(text));
            return;
        };
        let Some(path) = self.pick(ctx, FileRequest::ExportOverview) else {
            return;
        };
        let lanes: Vec<Paint> = self
            .model
            .rows
            .iter()
            .map(|row| Paint::from(&row.instrument))
            .collect();
        let subtitle = format!(
            "{} bpm, realigns every {} {}",
            self.model.bpm.bpm(),
            mixed_number(overview.cycle()),
            unit(overview.cycle(), "beat"),
        );
        let audible: Vec<bool> = (0..lanes.len())
            .map(|lane| self.model.is_audible(lane))
            .collect();
        let style = theme::overview_file_style(&lanes, &audible, self.file_stem(), subtitle);
        // The page is laid out on the export's thread too, like the other files are rendered.
        self.start_export(ctx, path, None, move |out| {
            let sheet = overview_sheet(&overview, OVERVIEW_FILE_WIDTH, HEADER_HEIGHT);
            write_overview_svg(out, &sheet, &style)
        });
    }

    /// Runs an export on another thread, so the window stays alive while a
    /// long pattern is rendered, and shows that it is running. The result
    /// arrives in [`collect_export`](Self::collect_export).
    fn start_export(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        span: Option<Beats>,
        render: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError> + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        let wake = Wake(ctx.clone());
        self.host.spawn(Box::new(move || {
            // The window may be gone by now; nobody is left to tell then.
            let _ = sender.send(export_file(&path, span, render));
            drop(wake);
        }));
        self.export = Some(receiver);
        self.set_status(Ok("Exporting…".to_owned()));
    }

    /// Shows the result of the export that was running, once it has finished.
    /// An export that failed keeps the window open, so the problem can be
    /// read. A close that waited for it is carried out at the end of the
    /// frame, by [`close_if_waiting`](Self::close_if_waiting).
    fn collect_export(&mut self) {
        let Some(outcome) = self.export.as_ref().map(Receiver::try_recv) else {
            return;
        };
        let result = match outcome {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("The export stopped before it was finished".to_owned())
            }
        };
        let failed = result.is_err();
        self.export = None;
        self.set_status(result);
        if failed && matches!(self.window, Window::ClosingAfterExport(_)) {
            // The window stays, so that the problem can be read.
            self.window = Window::Open;
        }
    }

    /// Carries out a close that waited for an export, once no export is
    /// running. A pattern changed during the wait is asked about again.
    fn close_if_waiting(&mut self, ctx: &egui::Context) {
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

    /// Shows the outcome of a file action: `Ok` text normally, `Err` text as a warning.
    fn set_status(&mut self, result: Result<String, String>) {
        let status = match result {
            Ok(text) => Status {
                text,
                is_error: false,
            },
            Err(text) => Status {
                text,
                is_error: true,
            },
        };
        self.status = Some((Source::Files, status));
    }

    /// Shows what playback has to say about a sound file that could not be loaded.
    fn warn_about_sounds(&mut self, text: String) {
        let status = Status {
            text,
            is_error: true,
        };
        self.status = Some((Source::Sounds, status));
    }

    /// The sentence the top bar shows, without where it comes from.
    #[cfg(test)]
    fn shown(&self) -> Option<&Status> {
        self.status.as_ref().map(|(_, status)| status)
    }

    /// Starts playback, or stops it if it is running. Does nothing without sound.
    ///
    /// Starting is from beat 0, so every track lines up again. A sound file
    /// that could not be loaded is tried again first, so that a file put back
    /// since then is heard, as it would be in an export. Only then: nothing
    /// looks at the disk while all sounds are in order. Play is not sent ahead
    /// of a change the audio thread has no room for yet (see
    /// [`ready_to_play`](Self::ready_to_play)).
    fn toggle_play(&mut self) {
        let Some(playing) = self.audio.playing() else {
            return;
        };
        let command = if playing {
            Command::Stop
        } else {
            self.alignment = Alignment::FromStart;
            if matches!(self.sounds, Sounds::StandIn(_)) {
                self.audio.forget_arrangement();
            }
            if !self.ready_to_play() {
                self.audio.hold(Command::Play, self.host.now());
                return;
            }
            Command::Play
        };
        self.audio.send_transport(command, false, self.host.now());
    }

    /// Sends `command` again if it is the one the audio thread did not take
    /// and its time has come (see [`AudioLink::due`]).
    ///
    /// A Stop never waits. It is tried again before anything else in a frame,
    /// ahead of a file dialog that the frame may open. A Play waits until it
    /// is [ready](Self::ready_to_play), so that it never starts with older
    /// settings, and is tried again at the end of the frame, after its edits.
    fn retry(&mut self, command: Command, now: Instant) {
        if !self.audio.due(command, now) {
            return;
        }
        if command == Command::Play && !self.ready_to_play() {
            self.audio.hold(command, now + RETRY_INTERVAL);
        } else {
            self.audio.send_transport(command, true, self.host.now());
        }
    }

    /// Whether Play can be sent now. Pending changes are sent first, and Play
    /// has to wait only if the audio thread's queue refused one of them, or
    /// the first beats would be played without it. Another kind of problem
    /// does not hold Play back.
    fn ready_to_play(&mut self) -> bool {
        !self.audio.pending(&Snapshot::of(&self.model)) || !self.send_changes()
    }

    /// The pattern with the sound of every track at `sample_rate`.
    ///
    /// A custom sound that cannot be loaded is replaced by the instrument's
    /// first built-in sound, so playback always works. Each such problem is
    /// also returned as a sentence.
    ///
    /// With [`Which::HeardTracks`], a track that is not heard gets the built-in
    /// sound too, and its file is not looked at. It stays in the arrangement,
    /// silent, so the length of the pattern does not change. Its file no longer
    /// counts for how long a WAV export lets the last sounds ring out.
    fn resolve_arrangement(
        &mut self,
        sample_rate: u32,
        which: Which,
    ) -> (Arrangement, Vec<Problem>) {
        // Two tracks with the same file have one problem; two files of the
        // same name in different folders have two, although the sentences
        // read the same.
        let mut problems: Vec<Problem> = Vec::new();
        let sounds: Vec<SoundSet> = self
            .model
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                if which == Which::HeardTracks && !self.model.is_audible(index) {
                    return self.library.stand_in(row, sample_rate);
                }
                self.library
                    .sound_for(row, sample_rate)
                    .unwrap_or_else(|text| {
                        // Only a sound from a file can fail.
                        if let SoundChoice::Custom(path) = &row.sound
                            && problems
                                .iter()
                                .all(|known| known.file.as_ref() != Some(path))
                        {
                            let file = Some(path.clone());
                            problems.push(Problem { file, text });
                        }
                        self.library.stand_in(row, sample_rate)
                    })
            })
            .collect();
        // Sounds of tracks that were removed or changed are no longer needed.
        self.library.retain_used(&self.model.rows);
        let (arrangement, problem) = arrange(Layout::of(&self.model), &self.model, sounds);
        problems.extend(problem);
        (arrangement, problems)
    }

    /// Like [`resolve_arrangement`](Self::resolve_arrangement), and shows any
    /// sound problem in the status line. Several problems are summed up, so
    /// that the line stays short however many tracks there are.
    ///
    /// One case shows nothing. With `again`, nothing asked for this
    /// arrangement: it is the last one once more, for an audio thread that
    /// refused it, for a new output, or because an export looked at a sound
    /// file again. If it then has the same to say about
    /// the same files, that is no news, and it does not replace a file
    /// problem that was reported in between.
    fn build_arrangement(&mut self, sample_rate: u32, again: bool) -> Arrangement {
        let (arrangement, problems) = self.resolve_arrangement(sample_rate, Which::EveryTrack);
        let before = std::mem::replace(&mut self.sounds, Sounds::AsChosen);
        let warning = match problems.as_slice() {
            [] => None,
            [one] => Some(format!("{}; using the default sound instead", one.text)),
            [first, ..] => Some(format!(
                "{} sound files could not be loaded; using the default sounds instead (first: {})",
                problems.len(),
                first.text
            )),
        };
        if let Some(warning) = warning {
            // The last arrangement built again, with the same wrong with the
            // same files, is no news, and must not hide a file problem that
            // was reported since. One that was asked for (Play, a sound
            // picked, an edit, Undo) does report, whatever is shown.
            let known = matches!(&before, Sounds::StandIn(earlier) if *earlier == problems);
            let file_error = self
                .status
                .as_ref()
                .is_some_and(|(source, shown)| *source == Source::Files && shown.is_error);
            if !(again && known && file_error) {
                self.warn_about_sounds(warning);
            }
            self.sounds = Sounds::StandIn(problems);
        } else if self
            .status
            .as_ref()
            .is_some_and(|(source, _)| *source == Source::Sounds)
        {
            // The file is back: the warning about it is no longer true. A
            // sentence about anything else stays.
            self.status = None;
        }
        arrangement
    }

    /// Gives the audio thread any pattern, sounds, tempo, volume or equalizer
    /// it has not seen yet (see [`AudioLink::send`]). Returns whether the
    /// queue refused something.
    fn send_changes(&mut self) -> bool {
        let wanted = Snapshot::of(&self.model);
        // In two steps: building the arrangement needs `self` as a whole.
        let again = self.audio.repeats_the_last_offer(&wanted);
        let arrangement = self
            .audio
            .arrangement_needed(&wanted)
            .map(|sample_rate| self.build_arrangement(sample_rate, again));
        let refused = self.audio.send(&wanted, arrangement);
        if self.audio.has_arrangement(&wanted) {
            let unsent =
                std::mem::replace(&mut self.order_changed_while_playing, OrderChange::Settled);
            if unsent == OrderChange::Unsent && self.audio.playing() == Some(true) {
                // The audio thread publishes the positions in the new
                // order from its next buffer on: draw again after that.
                let buffer = self.audio.buffer_duration();
                self.look_again = Some(self.host.now() + buffer + FRAME_INTERVAL);
            }
        }
        refused
    }
}

/// Pairs the tracks with their sounds and with what the model says about each
/// row: its strip, its name and its own tempo.
///
/// The model cannot make a step the audio refuses, so this does not fail
/// there; if it ever did, the problem is returned as a sentence next to a
/// silent arrangement, for the status line, instead of being hidden.
fn arrange(layout: Layout, model: &Model, sounds: Vec<SoundSet>) -> (Arrangement, Option<Problem>) {
    let tracks: Vec<_> = layout.pattern.tracks.into_iter().zip(sounds).collect();
    let built = Arrangement::from_tracks(tracks).map(|arrangement| {
        let arrangement = arrangement
            .with_strips(
                (0..model.rows.len())
                    .filter_map(|index| model.strip_settings(index))
                    .collect(),
            )
            .with_track_ids(layout.ids);
        // Tells the audio which tracks keep their own tempo, so a change of
        // the master tempo does not move them (the pattern holds their steps
        // converted for the current master tempo).
        match layout.converted_for {
            Some(master) => arrangement.with_own_tempo_tracks(master, layout.own_tempos),
            None => arrangement,
        }
    });
    match built {
        Ok(arrangement) => (arrangement, None),
        Err(error) => {
            let text = describe(&error);
            (Arrangement::default(), Some(Problem { file: None, text }))
        }
    }
}

/// The status after a save: what was saved, and which tracks' notation text
/// (counted from 0 in `invalid`) it could not keep, because it is not valid
/// and the file holds the track's last valid cell instead.
fn saved_text(path: &Path, invalid: &[usize]) -> String {
    let name = file_name(path);
    let numbers: Vec<String> = invalid
        .iter()
        .map(|index| (index + 1).to_string())
        .collect();
    match numbers.as_slice() {
        [] => format!("Saved {name}"),
        [one] => format!("Saved {name}, without the invalid text in track {one}"),
        [first @ .., last] => format!(
            "Saved {name}, without the invalid text in tracks {} and {last}",
            first.join(", ")
        ),
    }
}

/// The sentence for a pattern the audio cannot play.
fn describe(error: &ArrangementError) -> String {
    format!("the pattern cannot be played: {error}")
}

/// Renders an export and writes it to `path`. This is the slow part, which
/// runs on another thread. `render` writes the file a little at a time, so a
/// long export needs no memory for the whole of it. The file is written whole
/// or not at all (see [`write_atomically_with`]), so an app that is ended
/// during an export cannot leave a broken file. The window waits for the export
/// before it closes, so the temporary file is only left behind when the system
/// ends the app. The result is the status text or the problem:
/// "Exported 15 beats to name.mid", or just "Exported name.svg" when the file
/// does not cover a span of the music (`span` is `None`).
fn export_file(
    path: &Path,
    span: Option<Beats>,
    render: impl FnOnce(&mut BufWriter<File>) -> Result<(), ExportError>,
) -> ExportResult {
    let written = write_atomically_with(path, |out| render(out).map_err(std::io::Error::other))
        .map_err(|error| error.to_string());
    match written {
        Ok(()) => Ok(span.map_or_else(
            || format!("Exported {}", file_name(path)),
            |span| {
                format!(
                    "Exported {} {} to {}",
                    mixed_number(span),
                    unit(span, "beat"),
                    file_name(path)
                )
            },
        )),
        Err(error) => Err(format!("Could not export {}: {error}", file_name(path))),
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

/// Draws the offer to bring back the pattern of the last session over the window and returns the answer, once given.
fn offer_recovery(ctx: &egui::Context) -> Option<Offer> {
    let mut answer = None;
    egui::Modal::new(egui::Id::unique("recovered pattern")).show(ctx, |ui| {
        ui.heading("Unsaved pattern");
        ui.label(
            "Syzygy was ended by the system while the pattern had changes that were not saved.",
        );
        ui.horizontal(|ui| {
            for (label, choice) in [
                ("Restore it", Offer::Restore),
                ("Discard it", Offer::Discard),
            ] {
                if ui.button(label).clicked() {
                    answer = Some(choice);
                }
            }
        });
    });
    answer
}

/// What the user is doing that decides how changes to the pattern are grouped into undo steps.
fn gesture_of(ctx: &egui::Context) -> Gesture {
    let field = ctx
        .memory(egui::Memory::focused)
        .filter(|_| ctx.text_edit_focused());
    match field {
        Some(id) => Gesture::Typing(Field(id.value())),
        None if ctx.input(|input| input.pointer.any_down()) => Gesture::Dragging,
        None => Gesture::Idle,
    }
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

/// Draws the question about unsaved changes over the window and returns the answer, once given.
fn ask_about_unsaved(
    ctx: &egui::Context,
    name: &str,
    discard_hint: Option<&str>,
) -> Option<Answer> {
    let mut answer = None;
    egui::Modal::new(egui::Id::unique("unsaved changes")).show(ctx, |ui| {
        ui.heading("Unsaved changes");
        ui.label(format!("{name} has changes that are not saved."));
        if let Some(hint) = discard_hint {
            ui.label(hint);
        }
        ui.horizontal(|ui| {
            for (label, choice) in [
                ("Save changes", Answer::Save),
                ("Discard changes", Answer::Discard),
                ("Cancel", Answer::Cancel),
            ] {
                if ui.button(label).clicked() {
                    answer = Some(choice);
                }
            }
        });
    });
    answer
}

/// The last part of a path, for messages. Falls back to the whole path.
fn file_name(path: &Path) -> String {
    display_name(path)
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
        let unanswered = match &self.window {
            Window::Open => true,
            Window::ClosingAfterExport(agreed) => **agreed != self.model,
            Window::Closing => false,
        };
        let changed = self.save_point.has_new_edits(&self.model);
        if unanswered
            && changed
            && let Some(path) = &self.recovery_path
            && self.save_point.needs_recovery(&self.model)
        {
            let _ = recovery::write(path, &self.model);
        }

        let Some(path) = &self.session_path else {
            return;
        };
        if self.save_point.path() == Some(path) {
            return;
        }
        if !unanswered && changed {
            // Discard leaves the original file alone and detaches the draft.
            let _ = storage::session::write(path, &self.model, None);
        } else if let SavePoint::File { path: file, holds } = &self.save_point {
            // Even if recovery is declined, return to this file. Only its
            // saved contents may be used as a fallback if it goes missing.
            let _ = storage::session::write(path, holds, Some(file));
        }
    }
}

#[cfg(test)]
mod edit_tests;

#[cfg(test)]
mod hardware_tests;

#[cfg(test)]
mod maker_tests;

#[cfg(test)]
mod reorder_tests;

#[cfg(test)]
mod replay_tests;

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod ui_tests;

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::io::Write;
    use std::rc::Rc;

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT as _, Queryable as _};
    use syzygy::model::StripChoice;
    use syzygy_audio::{EqSettings, StripSettings, TrackId};
    use syzygy_engine::{Instrument, Tempo, Track};

    use super::test_support::{
        quiet, quiet_with_host, silent_with_host, starter_at, with_quieter_ride, with_sound,
    };
    use super::*;
    use crate::fake::{self, Call, FakeHost, Queue, SharedHost, SharedOutput};
    use crate::fixtures::{four_tracks, row, row_mut};
    use syzygy_audio::builtin_sound;

    /// A playback position with every track at `beats`.
    fn steady(beats: f64) -> Position {
        Position::steady(beats)
    }

    fn tempo(bpm: u16) -> Tempo {
        Tempo::clamped(bpm)
    }

    /// An app whose host has no sound output, as on a machine without a sound card.
    fn silent() -> DrumApp {
        silent_with_host().0
    }

    /// Chooses `action` as a menu would, answering the file dialog with `path`,
    /// and lets an export that was started run to its end, as the other thread would.
    fn export(app: &mut DrumApp, host: &SharedHost, action: MenuAction, path: &Path) {
        let ctx = egui::Context::default();
        host.borrow_mut().answers.push_back(path.to_owned());
        app.perform(action, &ctx, Instant::now());
        fake::run_jobs(host);
        app.collect_export();
    }

    fn calls(output: &SharedOutput) -> Vec<Call> {
        output.borrow().calls.clone()
    }

    fn harness() -> Harness<'static, DrumApp> {
        harness_for(quiet())
    }

    /// The opening window with the same size and style as the application.
    fn harness_for(app: DrumApp) -> Harness<'static, DrumApp> {
        Harness::builder()
            .with_size(crate::OPENING_SIZE)
            .with_context_setup(theme::install)
            .build_eframe(|_| app)
    }

    #[test]
    fn a_first_launch_shows_the_starter_groove_with_nothing_to_save() {
        let first_launch = DrumApp::new(Box::new(FakeHost(fake::host([]))));
        assert_eq!(first_launch.model, Model::default());
        assert!(!first_launch.is_edited());
    }

    fn assert_starter_fits(beat: Option<f64>) {
        let mut harness = harness_for(starter_at(beat));
        harness.run();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, crate::OPENING_SIZE);
        for label in [
            "Track 1 step 1: accent",
            "Track 2 step 1: accent",
            "Track 3 step 5: accent",
            "Track 4 step 3: rest",
            "Add track",
        ] {
            let rect = harness.get_by_label(label).rect();
            assert!(
                window.contains_rect(rect),
                "{label} at {rect:?} outside {window:?}"
            );
        }
        harness.get_by_label("Realigns every 42 beats (10½ bars of 4/4)");
    }

    #[test]
    fn the_opening_window_shows_all_starter_rows_and_add_track_without_scrolling() {
        assert_starter_fits(None);
        assert_starter_fits(Some(1.3));
    }

    #[test]
    fn add_track_is_reachable_with_the_no_sound_notice() {
        let app = DrumApp::new(Box::new(FakeHost(fake::host([]))));
        let mut harness = harness_for(app);
        harness.run();
        harness.get_by_label_contains("No sound");
        let before = harness.state().model.rows.len();
        harness.get_by_label("Add track").scroll_to_me();
        harness.run();
        harness.get_by_label("Add track").click();
        harness.run();
        assert_eq!(harness.state().model.rows.len(), before + 1);
    }

    #[test]
    fn clicking_a_step_changes_the_model() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness.get_by_label("Track 2 step 3: rest").click();
        harness.run();
        let hi_hat = harness.state().model.rows.get(1).ok_or("no hi-hat row")?;
        assert_eq!(hi_hat.notation, "X.x.");
        harness.get_by_label("Track 2 step 3: stroke");
        Ok(())
    }

    #[test]
    fn right_clicking_a_step_clears_it() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness
            .get_by_label("Track 2 step 1: accent")
            .click_secondary();
        harness.run();
        let hi_hat = harness.state().model.rows.get(1).ok_or("no hi-hat row")?;
        assert_eq!(hi_hat.notation, "....");
        Ok(())
    }

    #[test]
    fn own_tempo_starts_from_the_master_tempo() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness.get_by_label("Track 1 own tempo").click();
        harness.run();
        let ride = harness.state().model.rows.first().ok_or("no ride row")?;
        assert_eq!(ride.own_bpm, Some(tempo(100)));
        harness.get_by_label("Track 1 own tempo BPM");
        Ok(())
    }

    #[test]
    fn every_track_has_a_sound_drop_down() {
        let harness = harness();
        harness.get_by_label("Track 1 sound");
        harness.get_by_label("Track 4 sound");
    }

    #[test]
    fn choosing_a_builtin_sound_changes_the_model_and_sends_it() -> Result<(), Box<dyn Error>> {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();
        output.borrow_mut().calls.clear();
        harness.get_by_label("Track 1 sound").click();
        harness.run();
        harness.get_by_label("Dark").click();
        harness.run();
        let ride = harness.state().model.rows.first().ok_or("no ride row")?;
        assert_eq!(ride.sound, SoundChoice::Builtin(1));
        assert!(
            matches!(calls(&output).as_slice(), [Call::Arrangement(_)]),
            "the new sound is sent"
        );
        Ok(())
    }

    #[test]
    fn the_master_controls_exist() {
        let harness = harness();
        harness.get_by_label("Master volume");
        harness.get_by_label("Master equalizer low");
        harness.get_by_label("Master equalizer mid");
        harness.get_by_label("Master equalizer high");
        harness.get_by_label("Reset master equalizer");
    }

    #[test]
    fn changing_the_master_in_the_window_sends_it() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.state_mut().model.master.set_eq(3, 0, -3);
        harness.run();
        output.borrow_mut().calls.clear();
        harness.run();
        assert_eq!(calls(&output), Vec::new());
        // The Reset button is a change made through the window.
        harness.get_by_label("Reset master equalizer").click();
        harness.run();
        assert_eq!(calls(&output), vec![Call::Master(StripSettings::NEUTRAL)]);
    }

    #[test]
    fn the_reset_button_makes_the_master_equalizer_flat() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.state_mut().model.master.set_eq(3, 0, -3);
        harness.run();
        harness.get_by_label("Reset master equalizer").click();
        harness.run();
        assert!(harness.state().model.master.eq.is_flat());
        assert_eq!(
            calls(&output).last(),
            Some(&Call::Master(StripSettings::NEUTRAL))
        );
    }

    #[test]
    fn add_track_adds_a_row() {
        // Tall enough that the button below the rows is on screen.
        let mut harness = Harness::builder()
            .with_size(egui::vec2(1000.0, 900.0))
            .build_ui_state(|ui, app: &mut DrumApp| app.show(ui), quiet());
        theme::install(&harness.ctx);
        harness.run();
        harness.get_by_label("Add track").click();
        harness.run();
        assert_eq!(harness.state().model.rows.len(), 5);
    }

    #[test]
    fn play_without_audio_does_nothing() {
        let mut harness = harness();
        harness.get_by_label("Play").click();
        harness.run();
        assert_eq!(harness.state().model.rows.len(), 4);
        harness.get_by_label("Play");
    }

    #[test]
    fn audio_error_is_shown() {
        let mut harness = harness_for(silent());
        harness.run();
        harness.get_by_label_contains("no audio output device available");
    }

    #[test]
    fn the_file_buttons_exist() {
        let harness = harness();
        harness.get_by_label("Open…");
        harness.get_by_label("Save as…");
        harness.get_by_label("Export MIDI…");
        harness.get_by_label("Export WAV…");
    }

    /// Whether the audio thread was given the arrangement the model asks for.
    fn has_arrangement(app: &DrumApp) -> bool {
        app.audio.has_arrangement(&Snapshot::of(&app.model))
    }

    /// Whether something of the model has not been given to the audio thread.
    fn is_pending(app: &DrumApp) -> bool {
        app.audio.pending(&Snapshot::of(&app.model))
    }

    fn status_text(app: &DrumApp) -> Result<&str, &'static str> {
        app.shown()
            .map(|status| status.text.as_str())
            .ok_or("no status")
    }

    #[test]
    fn save_then_open_restores_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("pattern.json");
        let mut saver = quiet();
        saver.model.cycle_step(0, 1);
        saver.model.set_own_bpm(1, Some(tempo(133)));
        saver.model.bpm = tempo(87);
        saver.save_to(&path);
        assert_eq!(status_text(&saver)?, "Saved pattern.json");

        let (mut opener, output, _host) = with_sound();
        opener.send_changes();
        output.borrow_mut().calls.clear();
        opener.open_from(&path);
        assert_eq!(opener.model, saver.model);
        opener.send_changes();
        // Everything is sent again, the master too, although it did not change.
        assert!(matches!(
            calls(&output).as_slice(),
            [Call::Arrangement(_), Call::Tempo(87), Call::Master(_)]
        ));
        // So is a pattern that equals the one already playing.
        output.borrow_mut().calls.clear();
        opener.open_from(&path);
        opener.send_changes();
        assert_eq!(calls(&output).len(), 3);
        assert_eq!(status_text(&opener)?, "Opened pattern.json");
        assert_eq!(opener.shown().map(|s| s.is_error), Some(false));
        Ok(())
    }

    #[test]
    fn opening_a_missing_file_keeps_the_model() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        let before = app.model.clone();
        app.open_from(&directory.path().join("missing.json"));
        assert_eq!(app.model, before);
        app.send_changes();
        assert_eq!(calls(&output), Vec::new());
        assert!(status_text(&app)?.starts_with("Could not open missing.json"));
        assert_eq!(app.shown().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn exporting_midi_writes_a_midi_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.mid");
        let (mut app, host) = quiet_with_host();
        export(&mut app, &host, MenuAction::ExportMidi, &path);
        assert!(std::fs::read(&path)?.starts_with(b"MThd"));
        assert_eq!(status_text(&app)?, "Exported 15 beats to groove.mid");
        Ok(())
    }

    #[test]
    fn exporting_wav_writes_a_wav_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let (mut app, host) = quiet_with_host();
        export(&mut app, &host, MenuAction::ExportWav, &path);
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert_eq!(status_text(&app)?, "Exported 15 beats to groove.wav");
        Ok(())
    }

    #[test]
    fn exporting_wav_applies_the_master_and_track_strips() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let flat = directory.path().join("flat.wav");
        let boosted = directory.path().join("boosted.wav");
        let (mut app, host) = quiet_with_host();
        let wav = |app: &mut DrumApp, path: &Path| {
            export(app, &host, MenuAction::ExportWav, path);
        };
        let original = row(&app.model, 0)?.strip;
        wav(&mut app, &flat);
        app.model.master.set_eq(12, -12, 12);
        wav(&mut app, &boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // Back to flat gives the first file again.
        app.model.master.reset_eq();
        wav(&mut app, &boosted);
        assert_eq!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // So do a master volume and a track's volume.
        app.model.master.volume = 50;
        wav(&mut app, &boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        app.model.master.volume = 100;
        row_mut(&mut app.model, 0)?.strip.volume = 50;
        wav(&mut app, &boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        // Restore the whole strip so only the equalizer differs.
        let strip = &mut row_mut(&mut app.model, 0)?.strip;
        *strip = original;
        strip.eq.low = 12;
        wav(&mut app, &boosted);
        assert_ne!(std::fs::read(&flat)?, std::fs::read(&boosted)?);
        Ok(())
    }

    #[test]
    fn exporting_an_empty_pattern_is_an_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, host) = quiet_with_host();
        app.model.rows.clear();
        for (name, action) in [
            ("empty.mid", MenuAction::ExportMidi),
            ("empty.wav", MenuAction::ExportWav),
        ] {
            let path = directory.path().join(name);
            export(&mut app, &host, action, &path);
            assert!(!path.exists());
            assert!(status_text(&app)?.starts_with("Could not export"));
            assert_eq!(app.shown().map(|s| s.is_error), Some(true));
        }
        Ok(())
    }

    #[test]
    fn exporting_the_overview_writes_an_svg_page() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("overview.svg");
        let (mut app, host) = quiet_with_host();
        export(&mut app, &host, MenuAction::ExportOverview, &path);
        let text = std::fs::read_to_string(&path)?;
        assert!(text.starts_with("<?xml"));
        assert!(text.contains(r#"width="1000""#));
        // The title is the name of the file the pattern is in, which is none yet.
        assert!(text.contains("<title>Untitled</title>"));
        assert!(text.contains("<desc>100 bpm, realigns every 15 beats</desc>"));
        // The four tracks are named by number and instrument.
        assert!(text.contains(">4 Kick</text>"));
        assert_eq!(status_text(&app)?, "Exported overview.svg");
        assert_eq!(app.shown().map(|s| s.is_error), Some(false));
        assert_eq!(host.borrow().asked, vec![FileRequest::ExportOverview]);
        Ok(())
    }

    #[test]
    fn a_layout_that_changed_after_the_frame_was_drawn_asks_for_one_more_frame() {
        let (mut app, _host) = quiet_with_host();
        let ctx = egui::Context::default();
        // A frame with no input at all, in which `change` is done to the model after the snapshot.
        let mut delay_after = |change: &dyn Fn(&mut Model)| {
            let before = Layout::of(&app.model);
            change(&mut app.model);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                app.note_changes(&before, false, ui.ctx());
            });
            output.textures_delta.clear();
            output
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map(|viewport| viewport.repaint_delay)
        };
        // The first frames of a window ask for more (its fonts, say); let them pass.
        for _ in 0..3 {
            delay_after(&|_| {});
        }
        assert_eq!(delay_after(&|_| {}), Some(Duration::MAX));
        // The master volume is not part of the layout: nothing to draw again.
        assert_eq!(
            delay_after(&|model| model.master.volume = 50),
            Some(Duration::MAX)
        );
        // The pattern, and also what is not the pattern but is drawn from the layout.
        assert_eq!(
            delay_after(&|model| model.set_notation(0, "X.x.")),
            Some(Duration::ZERO)
        );
        assert_eq!(
            delay_after(&|model| model.set_own_bpm(1, Some(Tempo::clamped(133)))),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn the_overview_file_leaves_room_for_its_title_above_the_first_line()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("overview.svg");
        let (mut app, host) = quiet_with_host();
        export(&mut app, &host, MenuAction::ExportOverview, &path);
        let text = std::fs::read_to_string(&path)?;
        // The page is as tall as the same overview laid out with the header's room.
        let state = OverviewState::of(&app.model);
        let overview = state.overview().ok_or("no overview")?;
        let expected = overview_sheet(overview, OVERVIEW_FILE_WIDTH, HEADER_HEIGHT);
        let tag = text.lines().nth(1).ok_or("no svg tag")?;
        let height: f32 = tag
            .split(r#" height=""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|height| height.parse().ok())
            .ok_or("no height")?;
        assert!((height - expected.height()).abs() < 0.01, "{height}");
        // And the lane labels start below the subtitle, which ends at y = 54.
        let first_label = text
            .lines()
            .find(|line| line.contains(">1 Ride</text>"))
            .ok_or("no label")?;
        let y: f32 = first_label
            .split(r#" y=""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .and_then(|y| y.parse().ok())
            .ok_or("no y")?;
        assert!(y > 54.0, "{y}");
        Ok(())
    }

    /// The SVG of `model` as the export writes it, on a page `width` wide.
    fn overview_svg(
        model: &Model,
        width: f32,
        words: (&str, &str),
    ) -> Result<String, Box<dyn Error>> {
        let state = OverviewState::of(model);
        let overview = state.overview().ok_or("no overview")?;
        let sheet = overview_sheet(overview, width, HEADER_HEIGHT);
        let lanes: Vec<Paint> = model
            .rows
            .iter()
            .map(|row| (&row.instrument).into())
            .collect();
        let audible: Vec<bool> = (0..lanes.len())
            .map(|lane| model.is_audible(lane))
            .collect();
        let style =
            theme::overview_file_style(&lanes, &audible, words.0.to_owned(), words.1.to_owned());
        let mut bytes = Vec::new();
        write_overview_svg(&mut bytes, &sheet, &style)?;
        Ok(String::from_utf8(bytes)?)
    }

    /// The hex colour of `instrument` in the file.
    fn file_colour(instrument: Instrument) -> String {
        let colour = theme::instrument_accent(instrument, egui::Theme::Light);
        format!("#{:02x}{:02x}{:02x}", colour.r(), colour.g(), colour.b())
    }

    /// Where an attack box of the file starts, as (x, y): a rounded box has
    /// them as attributes, and a box that runs on to the next line is a path
    /// that starts one corner in.
    fn attack_start(node: &roxmltree::Node) -> Option<(f32, f32)> {
        if node.has_tag_name("rect") {
            return Some((
                node.attribute("x")?.parse().ok()?,
                node.attribute("y")?.parse().ok()?,
            ));
        }
        let mut start = node.attribute("d")?.strip_prefix('M')?.split(' ');
        let corner: f32 = start.next()?.parse().ok()?;
        let y: f32 = start.next()?.parse().ok()?;
        Some((corner - syzygy_export::look::STEP_RADIUS, y))
    }

    /// The attack boxes of the file drawn in `colour`: boxes as tall as a lane, rounded or run on.
    fn file_attacks<'a>(
        document: &'a roxmltree::Document<'_>,
        colour: &str,
    ) -> Vec<roxmltree::Node<'a, 'a>> {
        document
            .descendants()
            .filter(|node| node.attribute("fill") == Some(colour))
            .filter(|node| {
                let box_of_a_lane =
                    node.attribute("height") == Some("20") && node.attribute("rx") == Some("3");
                (node.has_tag_name("rect") && box_of_a_lane) || node.has_tag_name("path")
            })
            .collect()
    }

    #[test]
    fn a_step_cut_at_the_end_of_a_line_is_one_attack_and_a_tail_in_the_file()
    -> Result<(), Box<dyn Error>> {
        let model = ui_tests::model_from(ui_tests::THREE_OVER_FOUR)?;
        let (snare, kick) = (
            file_colour(Instrument::Snare),
            file_colour(Instrument::Kick),
        );
        for (width, cut) in [(1000.0, 1), (700.0, 1), (1500.0, 0)] {
            let text = overview_svg(&model, width, ("T", "S"))?;
            let document = roxmltree::Document::parse(&text)?;
            // 21 snare strokes and 28 of the kick, however the lines cut them.
            assert_eq!(file_attacks(&document, &snare).len(), 21, "{width}");
            assert_eq!(file_attacks(&document, &kick).len(), 28, "{width}");
            // The part of a cut step in the next line is a bar with no corners, a third as tall.
            let tails: Vec<_> = document
                .descendants()
                .filter(|node| node.has_tag_name("rect") && node.attribute("rx") == Some("0"))
                .collect();
            assert_eq!(tails.len(), cut, "{width}");
            for tail in &tails {
                assert_eq!(tail.attribute("fill"), Some(snare.as_str()));
                assert_eq!(tail.attribute("height"), Some("6.67"));
            }
            // Where it is cut the box runs on to the edge of its line.
            let runs_on = document
                .descendants()
                .filter(|node| node.has_tag_name("path"))
                .count();
            assert_eq!(runs_on, cut, "{width}");
            let bands = document
                .descendants()
                .filter(|node| node.attribute("rx") == Some("5"))
                .count();
            assert_eq!(bands, 7, "{width}");
            // In the last beat only the kick has an attack box.
            let beat_lines: Vec<f32> = document
                .descendants()
                .filter(|node| {
                    node.has_tag_name("line") && node.attribute("stroke-opacity") == Some("0.18")
                })
                .filter_map(|node| node.attribute("x1")?.parse().ok())
                .collect();
            let last = *beat_lines.last().ok_or("no beat line")?;
            let top: f32 = document
                .descendants()
                .filter(|node| {
                    node.has_tag_name("line") && node.attribute("stroke-opacity") == Some("0.18")
                })
                .filter_map(|node| node.attribute("y1")?.parse().ok())
                .fold(0.0, f32::max);
            let late = |colour: &str| {
                file_attacks(&document, colour)
                    .iter()
                    .filter_map(attack_start)
                    .filter(|(x, y)| *x >= last - 0.5 && *y > top)
                    .count()
            };
            assert_eq!((late(&snare), late(&kick)), (0, 1), "{width}");
        }
        // The file the export writes is this one.
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("overview.svg");
        let (mut app, host) = quiet_with_host();
        app.model = model.clone();
        export(&mut app, &host, MenuAction::ExportOverview, &path);
        let written = std::fs::read_to_string(&path)?;
        let words = ("Untitled", "100 bpm, realigns every 28 beats");
        let expected = overview_svg(&model, OVERVIEW_FILE_WIDTH, words)?;
        assert_eq!(written, expected);
        assert!(written.contains("<path "));
        Ok(())
    }

    /// The labels of the lanes the file draws fainter, and the file with strengths taken out.
    fn dimmed_in_file(text: &str) -> Result<(Vec<String>, Vec<String>), Box<dyn Error>> {
        let document = roxmltree::Document::parse(text)?;
        let dimmed = document
            .descendants()
            .filter(|node| node.has_tag_name("text") && node.attribute("font-size") == Some("11"))
            .filter(|node| node.attribute("fill-opacity").is_some())
            .filter_map(|node| node.text().map(str::to_owned))
            .collect();
        let shapes = document
            .descendants()
            .filter(roxmltree::Node::is_element)
            .map(|node| {
                let attributes: Vec<String> = node
                    .attributes()
                    .filter(|attribute| !attribute.name().ends_with("-opacity"))
                    .map(|attribute| format!("{}={}", attribute.name(), attribute.value()))
                    .collect();
                format!("{} {attributes:?}", node.tag_name().name())
            })
            .collect();
        Ok((dimmed, shapes))
    }

    #[test]
    fn the_file_dims_the_lanes_that_are_not_heard_like_the_panel() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut files = Vec::new();
        // All on, the snare muted, only the kick soloed.
        for (name, edit) in [
            ("on.svg", &(|_: &mut Model| {}) as &dyn Fn(&mut Model)),
            ("muted.svg", &|model: &mut Model| {
                for row in model.rows.iter_mut().take(1) {
                    row.muted = true;
                }
            }),
            ("solo.svg", &|model: &mut Model| {
                for row in model.rows.iter_mut().skip(1).take(1) {
                    row.solo = true;
                }
            }),
        ] {
            let path = directory.path().join(name);
            let (mut app, host) = quiet_with_host();
            app.model = ui_tests::model_from(ui_tests::COMBINED)?;
            edit(&mut app.model);
            export(&mut app, &host, MenuAction::ExportOverview, &path);
            files.push(std::fs::read_to_string(&path)?);
        }
        // Three different files.
        let distinct: std::collections::BTreeSet<&String> = files.iter().collect();
        assert_eq!(distinct.len(), 3);
        let reports: Vec<(Vec<String>, Vec<String>)> = files
            .iter()
            // A file that does not parse reports nothing, and the checks below fail.
            .map(|text| dimmed_in_file(text).unwrap_or_default())
            .collect();
        let dimmed: Vec<Vec<String>> = reports.iter().map(|report| report.0.clone()).collect();
        assert_eq!(
            dimmed,
            [vec![], vec!["1 Snare"], vec!["1 Snare", "3 Hi-hat"]]
        );
        // Everything is where it was, and the same meetings are marked.
        assert!(
            reports
                .iter()
                .zip(reports.iter().skip(1))
                .all(|(a, b)| a.1 == b.1)
        );
        Ok(())
    }

    #[test]
    fn the_title_of_the_overview_file_is_escaped() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("overview.svg");
        let (mut app, host) = quiet_with_host();
        app.save_point = SavePoint::File {
            path: PathBuf::from("a&b<script>\"c.tar.json"),
            holds: app.model.clone(),
        };
        export(&mut app, &host, MenuAction::ExportOverview, &path);
        let text = std::fs::read_to_string(&path)?;
        assert!(text.contains("<title>a&amp;b&lt;script&gt;&quot;c.tar</title>"));
        assert!(!text.contains("<script>"));
        Ok(())
    }

    #[test]
    fn an_overview_that_is_not_shown_is_not_exported_and_says_why() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("overview.svg");
        let mut with_own_tempo = quiet();
        with_own_tempo
            .model
            .set_own_bpm(0, Some(Tempo::clamped(120)));
        let mut too_long = quiet();
        for (row, length) in [32, 31, 29, 27].into_iter().enumerate() {
            too_long.model.set_length(row, length);
        }
        let mut empty = quiet();
        empty.model.rows.clear();
        for (mut app, reason) in [
            (with_own_tempo, "a track has its own tempo"),
            (too_long, "the pattern takes too many steps or beats"),
            (empty, "there are no tracks"),
        ] {
            let host = fake::host([]);
            app.host = Box::new(FakeHost(Rc::clone(&host)));
            export(&mut app, &host, MenuAction::ExportOverview, &path);
            let text = status_text(&app)?;
            assert!(
                text.starts_with(&format!("Could not export the overview: {reason}")),
                "{text}"
            );
            assert_eq!(app.shown().map(|s| s.is_error), Some(true));
            // Nobody was asked for a file, and none was written.
            assert_eq!(host.borrow().asked, Vec::new());
            assert!(!path.exists());
        }
        Ok(())
    }

    #[test]
    fn cancelling_the_overview_export_changes_nothing() {
        let (mut app, host) = quiet_with_host();
        app.perform(
            MenuAction::ExportOverview,
            &egui::Context::default(),
            Instant::now(),
        );
        assert_eq!(host.borrow().asked, vec![FileRequest::ExportOverview]);
        assert!(host.borrow().jobs.is_empty());
        assert!(app.status.is_none());
        assert!(app.export.is_none());
    }

    /// A short mono WAV file whose samples no built-in sound shares.
    fn write_wav(directory: &Path, name: &str) -> Result<PathBuf, Box<dyn Error>> {
        let path = directory.join(name);
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec)?;
        for sample in [0_i16, 12_000, -12_000, 6_000, 0] {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(path)
    }

    #[test]
    fn a_custom_wav_replaces_the_builtin_sound_of_its_track() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = write_wav(directory.path(), "hit.wav")?;
        let (mut app, _output, _host) = with_sound();
        app.send_changes();
        let (before, problems) = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(problems, Vec::new());

        app.set_custom_sound(0, path.clone());
        assert!(!has_arrangement(&app));
        assert_eq!(
            app.model.rows.first().map(|row| row.sound.clone()),
            Some(SoundChoice::Custom(path))
        );
        let (after, problems) = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(problems, Vec::new());
        assert_eq!(after.sounds().len(), 4);
        let first = after.sound(0).ok_or("no sound")?;
        assert_eq!(first.frames(), 5);
        assert_ne!(Some(first), before.sound(0));
        // The other tracks keep their sounds, and keep the same buffers.
        for track in 1..4 {
            let (old, new) = (before.sound(track), after.sound(track));
            assert!(old.zip(new).is_some_and(|(a, b)| a.is_same(b)));
        }
        Ok(())
    }

    /// The cache used to keep every WAV ever used (about 2 MB each) until the
    /// program ended; now a sound nobody uses is let go at the next rebuild.
    #[test]
    fn sounds_that_no_track_uses_any_more_are_dropped_from_the_cache() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let first = write_wav(directory.path(), "one.wav")?;
        let second = write_wav(directory.path(), "two.wav")?;
        let mut app = quiet();
        app.set_custom_sound(0, first);
        app.set_custom_sound(1, second.clone());
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(app.library.cached_files(), 2);

        // Track 1 goes back to a built-in sound: its file is not needed.
        app.model.set_sound(1, SoundChoice::Builtin(0));
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(app.library.cached_files(), 1);

        // Replacing the whole model (as opening a file does) frees the rest.
        app.model = four_tracks();
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(app.library.cached_files(), 0);
        // A file that is used again is simply read again.
        app.set_custom_sound(0, second);
        let (arrangement, problems) =
            app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        assert_eq!(problems, Vec::new());
        assert_eq!(arrangement.sound(0).map(SoundSet::frames), Some(5));
        Ok(())
    }

    /// The arrangement the app builds must mark own-tempo tracks, or changing the
    /// master tempo moves them: their strokes landed on other steps, and during a
    /// drag of the tempo some doubled and some vanished.
    #[test]
    fn changing_the_master_tempo_does_not_disturb_a_track_with_its_own_tempo()
    -> Result<(), Box<dyn Error>> {
        use syzygy_audio::Sequencer;

        const RATE: u32 = 8_000;
        // One track on its own 120 bpm; the master tempo is the thing that moves.
        let render = |changes: &[(usize, u16)]| -> Result<Vec<f32>, Box<dyn Error>> {
            let mut app = quiet();
            app.model.rows.truncate(1);
            app.model.set_notation(0, "Xx.gx");
            app.model.bpm = tempo(100);
            app.model.set_own_bpm(0, Some(tempo(120)));
            let mut sequencer = Sequencer::new(RATE, Tempo::new(100)?);
            let _ = sequencer.set_arrangement(app.resolve_arrangement(RATE, Which::EveryTrack).0);
            sequencer.play();
            let mut out = Vec::new();
            let mut done = 0;
            for &(frame, bpm) in changes.iter().chain(&[(24_000, 100)]) {
                let mut block = vec![0.0; frame - done];
                sequencer.render(&mut block);
                out.extend(block);
                done = frame;
                // What `send_changes` does when the tempo box changes.
                app.model.bpm = tempo(bpm);
                let _ =
                    sequencer.set_arrangement(app.resolve_arrangement(RATE, Which::EveryTrack).0);
                sequencer.set_tempo(Tempo::new(bpm)?);
            }
            Ok(out)
        };
        let steady = render(&[])?;
        let moved = render(&[(5_000, 200), (9_001, 37), (15_555, 400), (20_000, 20)])?;
        assert!(steady.iter().any(|sample| sample.abs() > 0.1));
        // Bit for bit: the track neither moved nor repeated nor lost a stroke.
        assert_eq!(steady, moved);
        Ok(())
    }

    #[test]
    fn a_missing_custom_sound_falls_back_and_says_so() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        let arrangement = app.build_arrangement(EXPORT_SAMPLE_RATE, false);
        // Playback still works, with the instrument's first built-in sound.
        let expected = builtin_sound(Instrument::Ride, 0, EXPORT_SAMPLE_RATE);
        assert!(arrangement.sound(0).ok_or("no sound")?.is_same(&expected));
        assert_eq!(arrangement.sounds().len(), 4);
        assert!(status_text(&app)?.starts_with("could not read gone.wav"));
        assert_eq!(app.shown().map(|s| s.is_error), Some(true));
        Ok(())
    }

    #[test]
    fn play_tries_a_sound_file_that_failed_again() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, output, _host) = with_sound();
        app.set_custom_sound(0, directory.path().join("hit.wav"));
        app.send_changes();
        assert!(matches!(app.sounds, Sounds::StandIn(_)));
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        write_wav(directory.path(), "hit.wav")?;
        output.borrow_mut().calls.clear();

        app.toggle_play();
        let sent = calls(&output);
        // The sounds go first, then Play.
        let arrangement = sent
            .first()
            .and_then(Call::arrangement)
            .ok_or("no arrangement was sent")?;
        assert_eq!(sent.last(), Some(&Call::Play));
        let rate = output.borrow().sample_rate;
        let stand_in = builtin_sound(Instrument::Ride, 0, rate);
        assert!(!arrangement.sound(0).ok_or("no sound")?.is_same(&stand_in));
        assert_eq!(app.sounds, Sounds::AsChosen);
        // The warning about the file is gone with its cause.
        assert_eq!(app.status, None);

        // With every sound in order, Play sends nothing but itself.
        output.borrow_mut().calls.clear();
        output.borrow_mut().playing = false;
        app.toggle_play();
        assert_eq!(calls(&output), vec![Call::Play]);
        Ok(())
    }

    #[test]
    fn a_status_about_something_else_stays_when_the_sound_is_back() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, _output, _host) = with_sound();
        app.set_custom_sound(0, directory.path().join("hit.wav"));
        app.send_changes();
        write_wav(directory.path(), "hit.wav")?;
        app.set_status(Ok("Saved".to_owned()));
        app.toggle_play();
        assert_eq!(app.sounds, Sounds::AsChosen);
        assert_eq!(status_text(&app)?, "Saved");
        Ok(())
    }

    #[test]
    fn a_repeated_warning_still_replaces_news_that_is_no_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, _output, _host) = with_sound();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        app.send_changes();
        app.set_status(Ok("Saved".to_owned()));
        app.audio.forget_arrangement();
        app.send_changes();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        Ok(())
    }

    #[test]
    fn a_warning_that_was_asked_for_is_shown_over_a_file_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, output, _host) = with_sound();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        app.send_changes();
        // Play tries the file again: the same warning, and it is shown.
        app.set_status(Err("Could not save loop.json".to_owned()));
        app.toggle_play();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        // So is the same warning about a file that was picked.
        app.set_status(Err("Could not save loop.json".to_owned()));
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        app.send_changes();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));

        // And a refused arrangement that has more to say when it is built again.
        output.borrow_mut().queue = Queue::Full(1);
        app.audio.forget_arrangement();
        assert!(app.send_changes());
        app.set_status(Err("Could not save loop.json".to_owned()));
        app.model
            .set_sound(1, SoundChoice::Custom(directory.path().join("lost.wav")));
        app.send_changes();
        assert!(status_text(&app)?.starts_with("2 sound files could not be loaded"));
        Ok(())
    }

    /// The warning comes back with every arrangement that is built, and one is
    /// built again when the audio thread had no room for it.
    #[test]
    fn a_warning_built_again_does_not_hide_why_nothing_was_exported() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let exported = directory.path().join("loop.wav");
        let (mut app, output, host) = with_sound();
        app.send_changes();
        let missing = directory.path().join("missing.wav");
        app.model.set_sound(0, SoundChoice::Custom(missing));
        output.borrow_mut().queue = Queue::Full(2);
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        // What the next frames do: one more refusal, then it is taken.
        assert!(app.send_changes());
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        assert!(!app.send_changes());
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        assert_eq!(app.shown().map(|shown| shown.is_error), Some(true));
        // The warning that was held back still counts: the file is tried
        // again at the next Play, which then reports it.
        assert!(matches!(app.sounds, Sounds::StandIn(_)));
        app.toggle_play();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        Ok(())
    }

    /// An export that a missing sound stopped, with the warning about that
    /// sound already replaced by why nothing was exported.
    fn refused_export(
        directory: &Path,
        missing: PathBuf,
    ) -> Result<(DrumApp, SharedOutput, SharedHost), Box<dyn Error>> {
        let (mut app, output, host) = with_sound();
        app.send_changes();
        app.model.set_sound(0, SoundChoice::Custom(missing));
        export(
            &mut app,
            &host,
            MenuAction::ExportWav,
            &directory.join("loop.wav"),
        );
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        Ok((app, output, host))
    }

    #[test]
    fn a_new_output_does_not_hide_why_nothing_was_exported() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let missing = directory.path().join("missing.wav");
        let (mut app, output, host) = refused_export(directory.path(), missing)?;
        // The device goes away and another one takes its place, unasked.
        output.borrow_mut().failed = true;
        let next = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        let now = host.borrow().clock;
        app.audio
            .reconnect_if_needed(app.host.as_mut(), app.model.bpm, now);
        app.send_changes();
        assert!(matches!(
            calls(&next).as_slice(),
            [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
        ));
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        // Play asks about the sound again, and is told.
        app.toggle_play();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        Ok(())
    }

    /// A file written a moment ago is looked at again by every export, which
    /// has the arrangement sent again: that alone is no news either.
    #[test]
    fn an_output_that_comes_back_after_a_refused_export_does_not_hide_why()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let broken = directory.path().join("hit.wav");
        std::fs::write(&broken, b"not a sound")?;
        let (mut app, output, host) = with_sound();
        app.set_custom_sound(0, broken);
        app.send_changes();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        // The device goes away, and nothing takes its place yet.
        output.borrow_mut().failed = true;
        let exported = directory.path().join("loop.wav");
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));

        let next = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&next)));
        let later = host.borrow().clock + RECONNECT_INTERVAL;
        app.audio
            .reconnect_if_needed(app.host.as_mut(), app.model.bpm, later);
        app.send_changes();
        assert!(matches!(
            calls(&next).as_slice(),
            [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
        ));
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        // Play asks about the sound, and is told.
        app.toggle_play();
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        Ok(())
    }

    #[test]
    fn a_warning_about_another_file_of_the_same_name_is_news() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let first = directory.path().join("kit-a").join("kick.wav");
        let second = directory.path().join("kit-b").join("kick.wav");
        let (mut app, output, host) = with_sound();
        app.model.set_sound(0, SoundChoice::Custom(first.clone()));
        app.send_changes();
        app.model.set_sound(0, SoundChoice::Custom(second));
        // The audio thread has no room while the export is refused, nor after.
        output.borrow_mut().queue = Queue::Full(2);
        let exported = directory.path().join("loop.wav");
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(app.send_changes());
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));

        // Undo: the other file, which reads the same in the warning.
        app.model.set_sound(0, SoundChoice::Custom(first));
        app.send_changes();
        assert!(matches!(app.status, Some((Source::Sounds, _))));
        assert!(status_text(&app)?.ends_with("using the default sound instead"));
        Ok(())
    }

    #[test]
    fn the_last_arrangement_again_reports_what_changed_in_a_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let missing = directory.path().join("hit.wav");
        let (mut app, output, _host) = refused_export(directory.path(), missing.clone())?;
        // The file is there now, but is no sound: the same file, another problem.
        std::fs::write(&missing, b"not a sound")?;
        age(&missing)?;
        output.borrow_mut().failed = true;
        let now = app.host.now();
        app.host = Box::new(FakeHost(fake::host([Ok(fake::output())])));
        app.audio
            .reconnect_if_needed(app.host.as_mut(), app.model.bpm, now);
        app.send_changes();
        assert!(matches!(app.status, Some((Source::Sounds, _))));
        Ok(())
    }

    #[test]
    fn play_waits_for_sounds_that_the_audio_thread_did_not_take() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, output, host) = with_sound();
        app.set_custom_sound(0, directory.path().join("hit.wav"));
        app.send_changes();
        write_wav(directory.path(), "hit.wav")?;
        output.borrow_mut().calls.clear();

        // The queue refuses the sounds: Play is not sent ahead of them.
        output.borrow_mut().queue = Queue::Full(1);
        app.toggle_play();
        assert_eq!(calls(&output), vec![]);
        assert!(!has_arrangement(&app));

        // Still full at the next try: Play goes on waiting.
        output.borrow_mut().queue = Queue::Full(1);
        let now = host.borrow().clock;
        retry_any(&mut app, now);
        assert_eq!(calls(&output), vec![]);
        // Not before the next try is due.
        retry_any(&mut app, now);
        assert_eq!(calls(&output), vec![]);

        // Once there is room, the sounds go first and Play after them.
        retry_any(&mut app, now + RETRY_INTERVAL);
        let sent = calls(&output);
        assert!(sent.first().and_then(Call::arrangement).is_some());
        assert_eq!(sent.last(), Some(&Call::Play));
        assert_eq!(sent.len(), 2);

        // A Stop that was not taken never waits for the sounds.
        app.audio.forget_arrangement();
        app.audio.hold(Command::Stop, now);
        output.borrow_mut().playing = true;
        output.borrow_mut().calls.clear();
        retry_any(&mut app, now);
        assert_eq!(calls(&output), vec![Call::Stop]);
        Ok(())
    }

    /// A change made to the model of a stopped window.
    type Change = fn(&mut DrumApp);

    /// Whether a command is the one that carries a certain change.
    type IsThe = fn(&Call) -> bool;

    fn mute_the_first_track(app: &mut DrumApp) {
        for row in app.model.rows.iter_mut().take(1) {
            row.muted = true;
        }
    }

    /// Sends the command that waits again, whichever it is, as a frame does.
    fn retry_any(app: &mut DrumApp, now: Instant) {
        app.retry(Command::Stop, now);
        app.retry(Command::Play, now);
    }

    fn slow_down(app: &mut DrumApp) {
        app.model.bpm = tempo(73);
    }

    fn turn_the_master_down(app: &mut DrumApp) {
        app.model.master.volume = 40;
    }

    fn add_a_track(app: &mut DrumApp) {
        app.model.add_row();
    }

    #[test]
    fn play_waits_for_any_change_that_the_audio_thread_did_not_take() {
        let changes: [(Change, IsThe); 4] = [
            (mute_the_first_track, |call| {
                matches!(call, Call::TrackStrip(0, _))
            }),
            (slow_down, |call| *call == Call::Tempo(73)),
            (turn_the_master_down, |call| matches!(call, Call::Master(_))),
            (add_a_track, |call| call.arrangement().is_some()),
        ];
        for (change, is_the_change) in changes {
            let (mut app, output, host) = with_sound();
            app.send_changes();
            output.borrow_mut().calls.clear();
            change(&mut app);

            output.borrow_mut().queue = Queue::Full(1);
            app.toggle_play();
            assert_eq!(calls(&output), vec![]);
            // Still full at the next try: Play goes on waiting.
            output.borrow_mut().queue = Queue::Full(1);
            let now = host.borrow().clock;
            retry_any(&mut app, now);
            assert_eq!(calls(&output), vec![]);

            retry_any(&mut app, now + RETRY_INTERVAL);
            let sent = calls(&output);
            assert_eq!(sent.len(), 2, "{sent:?}");
            assert!(sent.first().is_some_and(is_the_change), "{sent:?}");
            assert_eq!(sent.last(), Some(&Call::Play));

            // The frame of the change was refused, and there is room again when
            // Play is pressed: the change still goes first, at once.
            let (mut app, output, _host) = with_sound();
            app.send_changes();
            output.borrow_mut().calls.clear();
            change(&mut app);
            output.borrow_mut().queue = Queue::Full(1);
            app.send_changes();
            app.toggle_play();
            let sent = calls(&output);
            assert_eq!(sent.len(), 2, "{sent:?}");
            assert!(sent.first().is_some_and(is_the_change), "{sent:?}");
            assert_eq!(sent.last(), Some(&Call::Play));
        }
    }

    #[test]
    fn a_change_made_while_play_waits_is_sent_before_it() {
        let (mut app, output, host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        mute_the_first_track(&mut app);
        output.borrow_mut().queue = Queue::Full(1);
        app.toggle_play();

        slow_down(&mut app);
        let now = host.borrow().clock;
        retry_any(&mut app, now);
        let sent = calls(&output);
        assert!(
            matches!(
                sent.as_slice(),
                [Call::Tempo(73), Call::TrackStrip(0, _), Call::Play]
            ),
            "{sent:?}"
        );
    }

    #[test]
    fn a_refused_stop_does_not_wait_for_pending_changes() {
        let (mut app, output, host) = with_sound();
        app.send_changes();
        output.borrow_mut().playing = true;
        output.borrow_mut().calls.clear();
        output.borrow_mut().queue = Queue::Full(1);
        app.toggle_play();
        slow_down(&mut app);
        retry_any(&mut app, host.borrow().clock);
        assert_eq!(calls(&output), vec![Call::Stop]);
    }

    #[test]
    fn a_problem_that_is_not_a_full_queue_does_not_hold_play_back() {
        let (mut app, output, _host) = with_sound();
        output.borrow_mut().queue = Queue::Broken;
        app.toggle_play();
        // Play was tried at once, and nothing is left waiting.
        assert!(app.audio.retry_wait(Instant::now()).is_none());
        assert!(app.audio.error().is_some());
    }

    /// Writes another take over the file at `path`: longer than [`write_wav`]'s.
    fn replace_wav(path: &Path) -> Result<(), Box<dyn Error>> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec)?;
        for sample in [3_000_i16; 40] {
            writer.write_sample(sample)?;
        }
        writer.finalize()?;
        Ok(())
    }

    /// Makes the file at `path` an hour old, so the sound library trusts how
    /// it looks: a file written a moment ago is read again at the next check.
    fn age(path: &Path) -> Result<(), Box<dyn Error>> {
        let hour = Duration::from_secs(3600);
        let then = std::time::SystemTime::now() - hour;
        std::fs::File::options()
            .write(true)
            .open(path)?
            .set_modified(then)?;
        Ok(())
    }

    /// The sound the first track gets at `rate` from a library that has read nothing yet.
    fn fresh_sound(path: &Path, rate: u32) -> Result<SoundSet, Box<dyn Error>> {
        let mut app = quiet();
        app.set_custom_sound(0, path.to_owned());
        let (arrangement, problems) = app.resolve_arrangement(rate, Which::EveryTrack);
        assert_eq!(problems, Vec::new());
        Ok(arrangement.sound(0).ok_or("no sound")?.clone())
    }

    #[test]
    fn opening_a_pattern_reads_a_replaced_sound_file_again() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let replaced = write_wav(directory.path(), "hit.wav")?;
        let kept = write_wav(directory.path(), "kept.wav")?;
        age(&kept)?;
        let pattern = directory.path().join("pattern.json");
        let mut app = quiet();
        app.set_custom_sound(0, replaced.clone());
        app.set_custom_sound(1, kept);
        assert!(app.save_to(&pattern));
        let (old, _) = app.resolve_arrangement(44_100, Which::EveryTrack);
        let _ = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);

        replace_wav(&replaced)?;
        app.open_from(&pattern);
        for rate in [44_100, EXPORT_SAMPLE_RATE] {
            let (new, problems) = app.resolve_arrangement(rate, Which::EveryTrack);
            assert_eq!(problems, Vec::new());
            assert_eq!(new.sound(0), Some(&fresh_sound(&replaced, rate)?));
        }
        // The file that did not change was not read again.
        let (new, _) = app.resolve_arrangement(44_100, Which::EveryTrack);
        let (before, after) = (old.sound(1), new.sound(1));
        assert!(before.zip(after).is_some_and(|(a, b)| a.is_same(b)));
        Ok(())
    }

    #[test]
    fn exporting_leaves_playback_alone_when_a_file_read_again_is_the_same()
    -> Result<(), Box<dyn Error>> {
        for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
            let directory = tempfile::tempdir()?;
            // Written a moment before it is loaded, so its look is not trusted.
            let sound = write_wav(directory.path(), "ride.wav")?;
            let exported = directory.path().join("loop.wav");
            let (mut app, output, host) = with_sound();
            output.borrow_mut().sample_rate = playback_rate;
            app.set_custom_sound(0, sound);
            app.send_changes();
            output.borrow_mut().calls.clear();
            let reads = app.library.reads();

            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert!(exported.is_file());
            // The file was read again, and is the same: playback is not given
            // its sound anew, which would cut off a hit that is ringing.
            assert!(app.library.reads() > reads);
            assert!(has_arrangement(&app));
            app.send_changes();
            assert_eq!(calls(&output), Vec::new());
        }
        Ok(())
    }

    #[test]
    fn picking_a_loaded_sound_file_again_keeps_what_is_ringing() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "ride.wav")?;
        let (mut app, output, _host) = with_sound();
        let rate = output.borrow().sample_rate;
        app.set_custom_sound(0, sound.clone());
        app.send_changes();
        let first = fresh_sound(&sound, rate)?;
        let sent_sound = |output: &SharedOutput, track| {
            let sent = calls(output);
            let arrangement = sent.iter().rev().find_map(Call::arrangement)?;
            arrangement.sound(track).cloned()
        };
        let ringing = sent_sound(&output, 0).ok_or("no sound was sent")?;
        assert_eq!(ringing, first);

        // For another track, and for its own track once more: the file is
        // read again, and every track that uses it keeps the very same buffer,
        // on which the audio thread lets a sound ring on.
        for row in [1, 0] {
            output.borrow_mut().calls.clear();
            let reads = app.library.reads();
            app.set_custom_sound(row, sound.clone());
            assert_eq!(app.library.reads(), reads + 1);
            app.send_changes();
            for track in [0, row] {
                let now = sent_sound(&output, track).ok_or("no sound was sent")?;
                assert!(now.is_same(&ringing));
            }
        }

        // Another take in the file, picked again: that one is played.
        replace_wav(&sound)?;
        app.set_custom_sound(0, sound.clone());
        app.send_changes();
        let now = sent_sound(&output, 0).ok_or("no sound was sent")?;
        assert_ne!(now, ringing);
        assert_eq!(now, fresh_sound(&sound, rate)?);
        Ok(())
    }

    #[test]
    fn a_stop_asked_for_before_a_file_dialog_is_sent_before_it_opens() -> Result<(), Box<dyn Error>>
    {
        let (mut harness, menu, output, host) = with_menu();
        host.borrow_mut().watched = Some(Rc::clone(&output));
        output.borrow_mut().playing = true;
        harness.step();
        output.borrow_mut().calls.clear();

        // Both in one frame, Stop first.
        menu.send(MenuAction::TogglePlay)?;
        menu.send(MenuAction::SaveAs)?;
        harness.step();
        assert_eq!(host.borrow().asked.len(), 1);
        assert_eq!(host.borrow().heard_when_asked, vec![vec![Call::Stop]]);
        Ok(())
    }

    #[test]
    fn exporting_tells_playback_of_a_missing_sound_file_that_is_back() -> Result<(), Box<dyn Error>>
    {
        for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
            let directory = tempfile::tempdir()?;
            let sound = directory.path().join("hit.wav");
            let exported = directory.path().join("loop.wav");
            let (mut app, output, host) = with_sound();
            output.borrow_mut().sample_rate = playback_rate;
            app.set_custom_sound(0, sound.clone());
            app.send_changes();
            assert!(matches!(app.sounds, Sounds::StandIn(_)));

            // The file is put back while the pattern plays, and a WAV is exported.
            write_wav(directory.path(), "hit.wav")?;
            output.borrow_mut().calls.clear();
            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert!(exported.is_file());

            // What the end of the frame does: playback gets the file too.
            app.send_changes();
            assert!(matches!(app.sounds, Sounds::AsChosen));
            let sent = calls(&output);
            let arrangement = sent
                .first()
                .and_then(Call::arrangement)
                .ok_or("no arrangement was sent")?;
            assert_eq!(
                arrangement.sound(0),
                Some(&fresh_sound(&sound, playback_rate)?)
            );
        }
        Ok(())
    }

    #[test]
    fn a_stop_that_is_tried_again_does_not_wait_for_a_file_dialog() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "hit.wav")?;
        let exported = directory.path().join("loop.wav");
        let (mut harness, menu, output, host) = with_menu();
        harness.state_mut().set_custom_sound(0, sound.clone());
        harness.step();

        // Stop is asked for while playing, and the audio thread does not take it.
        output.borrow_mut().playing = true;
        output.borrow_mut().queue = Queue::Full(1);
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
        output.borrow_mut().calls.clear();

        // The next frame opens a file dialog, and what follows from it is
        // sent to the audio thread: Stop went before.
        std::fs::remove_file(&sound)?;
        host.borrow_mut().answers.push_back(exported);
        menu.send(MenuAction::ExportWav)?;
        harness.step();
        let sent = calls(&output);
        assert_eq!(sent.first(), Some(&Call::Stop), "{sent:?}");
        assert!(sent.iter().any(|call| call.arrangement().is_some()));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_bad_sound_file_replaced_by_a_good_one_that_looks_alike_is_played_and_exported()
    -> Result<(), Box<dyn Error>> {
        let then = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let set_time = |path: &Path| -> Result<(), Box<dyn Error>> {
            let file = std::fs::File::options().write(true).open(path)?;
            Ok(file.set_modified(then)?)
        };
        let directory = tempfile::tempdir()?;
        let good = write_wav(directory.path(), "good.wav")?;
        set_time(&good)?;
        // As long as the good one, with the same time, and not a WAV file.
        let sound = directory.path().join("take.wav");
        let length = usize::try_from(std::fs::metadata(&good)?.len())?;
        std::fs::write(&sound, vec![b'x'; length])?;
        set_time(&sound)?;
        let exported = directory.path().join("loop.wav");

        // Playback and the export both find it bad, each at its own rate.
        let (mut app, output, host) = with_sound();
        output.borrow_mut().sample_rate = 44_100;
        app.set_custom_sound(0, sound.clone());
        app.send_changes();
        assert!(matches!(app.sounds, Sounds::StandIn(_)));
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(!exported.exists());

        // The good file is moved into its place: Play and the export use it.
        std::fs::rename(&good, &sound)?;
        app.toggle_play();
        assert!(matches!(app.sounds, Sounds::AsChosen));
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(exported.is_file());
        Ok(())
    }

    #[test]
    fn exporting_reads_a_replaced_sound_file_again_for_playback_too() -> Result<(), Box<dyn Error>>
    {
        for playback_rate in [44_100, EXPORT_SAMPLE_RATE] {
            let directory = tempfile::tempdir()?;
            let sound = write_wav(directory.path(), "hit.wav")?;
            age(&sound)?;
            let exported = directory.path().join("loop.wav");
            let (mut app, output, host) = with_sound();
            output.borrow_mut().sample_rate = playback_rate;
            app.set_custom_sound(0, sound.clone());
            app.send_changes();
            // Warm the export's own cache, and see that an unchanged file changes nothing.
            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert!(has_arrangement(&app));
            let old = std::fs::read(&exported)?;

            replace_wav(&sound)?;
            output.borrow_mut().calls.clear();
            export(&mut app, &host, MenuAction::ExportWav, &exported);

            let control = directory.path().join("control.wav");
            let (mut fresh, fresh_host) = quiet_with_host();
            fresh.set_custom_sound(0, sound.clone());
            export(&mut fresh, &fresh_host, MenuAction::ExportWav, &control);
            let new = std::fs::read(&exported)?;
            assert_ne!(new, old);
            assert_eq!(new, std::fs::read(&control)?);

            // What the end of the frame does.
            app.send_changes();
            let sent = calls(&output);
            let arrangement = sent
                .first()
                .and_then(Call::arrangement)
                .ok_or("no arrangement was sent")?;
            assert_eq!(
                arrangement.sound(0),
                Some(&fresh_sound(&sound, playback_rate)?)
            );
        }
        Ok(())
    }

    #[test]
    fn a_refused_export_says_why_even_when_playback_changes_too() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "hit.wav")?;
        let exported = directory.path().join("loop.wav");
        let (mut app, _output, host) = with_sound();
        app.set_custom_sound(0, sound.clone());
        app.send_changes();

        std::fs::remove_file(&sound)?;
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        // What the end of the frame does.
        app.send_changes();
        assert!(status_text(&app)?.starts_with("Could not export loop.wav"));
        assert!(!exported.exists());
        assert!(matches!(app.sounds, Sounds::StandIn(_)));
        assert!(has_arrangement(&app));
        Ok(())
    }

    #[test]
    fn a_wav_export_needs_no_file_for_a_track_that_is_not_heard() -> Result<(), Box<dyn Error>> {
        let silencers: [Change; 2] = [
            |app| {
                for second in app.model.rows.iter_mut().skip(1).take(1) {
                    second.solo = true;
                }
            },
            |app| {
                for first in app.model.rows.iter_mut().take(1) {
                    first.muted = true;
                }
            },
        ];
        for silence_the_first in silencers {
            let directory = tempfile::tempdir()?;
            let missing = directory.path().join("gone.wav");
            let exported = directory.path().join("loop.wav");
            let control = directory.path().join("control.wav");
            // A first track of five steps against a second of four: without
            // the first the pattern would be shorter.
            let groove = || {
                let (mut app, host) = quiet_with_host();
                app.model.rows.truncate(2);
                app.model.set_notation(0, "X....");
                app.model.set_notation(1, "..X.");
                silence_the_first(&mut app);
                (app, host)
            };
            let (mut with_builtin, host) = groove();
            export(&mut with_builtin, &host, MenuAction::ExportWav, &control);

            let (mut app, host) = groove();
            app.set_custom_sound(0, missing.clone());
            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert_eq!(std::fs::read(&exported)?, std::fs::read(&control)?);
            // Playback still needs the file, and says that it is not there.
            let (_, problems) = app.resolve_arrangement(44_100, Which::EveryTrack);
            assert_eq!(problems.len(), 1);

            // A file that is there is not read for a track that is not heard.
            app.set_custom_sound(0, write_wav(directory.path(), "gone.wav")?);
            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert_eq!(app.library.cached_files(), 0);

            // Heard again, a missing file refuses the export.
            std::fs::remove_file(&missing)?;
            std::fs::remove_file(&exported)?;
            for row in &mut app.model.rows {
                row.muted = false;
                row.solo = false;
            }
            export(&mut app, &host, MenuAction::ExportWav, &exported);
            assert!(!exported.exists());
            assert!(
                status_text(&app)?
                    .starts_with("Could not export loop.wav: could not read gone.wav")
            );
        }
        Ok(())
    }

    #[test]
    fn a_missing_file_on_two_tracks_is_one_problem() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        app.set_custom_sound(2, directory.path().join("gone.wav"));
        let _ = app.build_arrangement(EXPORT_SAMPLE_RATE, false);
        let one = status_text(&app)?.to_owned();
        assert!(one.starts_with("could not read gone.wav"), "{one}");
        assert!(one.ends_with("; using the default sound instead"), "{one}");

        // A file of the same name in another folder is another file, although
        // what is said about it reads the same.
        let elsewhere = directory.path().join("other");
        std::fs::create_dir(&elsewhere)?;
        app.set_custom_sound(1, elsewhere.join("gone.wav"));
        let _ = app.build_arrangement(EXPORT_SAMPLE_RATE, false);
        assert!(
            status_text(&app)?.starts_with("2 sound files could not be loaded"),
            "{}",
            status_text(&app)?
        );
        Ok(())
    }

    #[test]
    fn exporting_wav_with_a_custom_sound_works() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "hit.wav")?;
        let path = directory.path().join("groove.wav");
        let (mut app, host) = quiet_with_host();
        app.set_custom_sound(0, sound);
        export(&mut app, &host, MenuAction::ExportWav, &path);
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert_eq!(status_text(&app)?, "Exported 15 beats to groove.wav");
        Ok(())
    }

    #[test]
    fn exporting_wav_with_a_missing_custom_sound_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("groove.wav");
        let (mut app, host) = quiet_with_host();
        app.set_custom_sound(0, directory.path().join("gone.wav"));
        export(&mut app, &host, MenuAction::ExportWav, &path);
        assert!(!path.exists());
        assert!(
            status_text(&app)?.starts_with("Could not export groove.wav: could not read gone.wav")
        );
        assert_eq!(app.shown().map(|s| s.is_error), Some(true));
        Ok(())
    }

    fn activity(playing: bool, position: Option<Position>) -> Activity {
        Activity {
            playing,
            settling: false,
            searching: false,
            retrying: None,
            position,
            buffer: Duration::ZERO,
            look_again: None,
        }
    }

    #[test]
    fn nothing_is_drawn_while_standing_still() {
        let app = quiet();
        assert_eq!(app.repaint_wait(activity(false, None)), None);
    }

    #[test]
    fn playing_waits_for_the_next_visible_change() {
        let app = quiet();
        // At 100 bpm each sixteenth lasts 150 ms.
        assert_eq!(
            app.repaint_wait(activity(true, Some(steady(0.0)))),
            Some(Duration::from_millis(150))
        );
    }

    #[test]
    fn playing_waits_one_buffer_longer_for_the_position_to_be_published() {
        let app = quiet();
        let buffered = Activity {
            buffer: Duration::from_millis(5),
            ..activity(true, Some(steady(0.0)))
        };
        assert_eq!(app.repaint_wait(buffered), Some(Duration::from_millis(155)));
    }

    #[test]
    fn playing_draws_once_more_when_the_new_order_is_due_even_if_the_next_change_is_far() {
        let app = quiet();
        let due = |look_again| Activity {
            look_again,
            buffer: Duration::from_millis(46),
            ..activity(true, Some(steady(0.0)))
        };
        let soon = Duration::from_millis(60);
        assert_eq!(app.repaint_wait(due(Some(soon))), Some(soon));
        // Never sooner than a frame, and never later than the usual wait.
        assert_eq!(
            app.repaint_wait(due(Some(Duration::ZERO))),
            Some(FRAME_INTERVAL)
        );
        assert_eq!(
            app.repaint_wait(due(Some(Duration::from_secs(5)))),
            app.repaint_wait(due(None))
        );
        // Not playing, there is nothing to look at again.
        let stopped = Activity {
            look_again: Some(soon),
            ..activity(false, None)
        };
        assert_eq!(app.repaint_wait(stopped), None);
    }

    #[test]
    fn playing_never_draws_faster_than_the_frame_interval() {
        let app = quiet();
        // A hair before a step: the wait would be microseconds, but is capped.
        assert_eq!(
            app.repaint_wait(activity(true, Some(steady(0.249_999)))),
            Some(FRAME_INTERVAL)
        );
        let settling = Activity {
            settling: true,
            ..activity(false, None)
        };
        assert_eq!(
            app.repaint_wait(settling),
            Some(FRAME_INTERVAL),
            "settling after Play or Stop draws at the frame interval too"
        );
    }

    #[test]
    fn playing_without_a_known_position_still_polls() {
        let app = quiet();
        assert_eq!(app.repaint_wait(activity(true, None)), Some(MAX_WAIT));
        assert_eq!(
            app.repaint_wait(activity(true, Some(steady(f64::NAN)))),
            Some(MAX_WAIT)
        );
    }

    /// The window as a person would see it while playing: the audio thread
    /// publishes the position once per buffer, and the window draws when its
    /// own schedule says. Returns how many frames were drawn, and how many
    /// times the playhead of the first track moved.
    fn play_for(
        app: &DrumApp,
        seconds: f64,
        buffer: Duration,
        latency: Duration,
    ) -> Result<(u32, u32), Box<dyn Error>> {
        let published = |at: f64| {
            // The audio thread has published the start of the last buffer
            // that began before `at`, on the clock that began when playback did.
            let length = buffer.as_secs_f64();
            let start = (at / length).floor() * length;
            start * 100.0 / 60.0
        };
        let ride = app.model.rows.first().ok_or("no ride")?;
        let (mut now, mut frames, mut moves) = (0.0_f64, 0_u32, 0_u32);
        let mut shown = None;
        while now < seconds {
            frames += 1;
            let rendered = Position::steady(published(now));
            let heard = rendered.delayed(latency, app.model.bpm, &app.model.rows);
            let step = syzygy::model::playhead_step(heard.of_track(0), ride);
            if shown != Some(step) {
                moves += u32::from(shown.is_some());
                shown = Some(step);
            }
            let wait = app
                .repaint_wait(Activity {
                    buffer,
                    ..activity(true, Some(heard))
                })
                .ok_or("no wake-up")?;
            now += wait.as_secs_f64();
        }
        Ok((frames, moves))
    }

    /// One move of the playhead costs one frame, however the wake-up falls in
    /// relation to the audio thread's buffers: waking at the predicted moment
    /// would find the old position (published one buffer too early) and need a
    /// second frame for the same move.
    #[test]
    fn one_playhead_move_draws_one_frame() -> Result<(), Box<dyn Error>> {
        let app = quiet();
        for buffer in [256.0 / 48_000.0, 512.0 / 44_100.0, 1024.0 / 48_000.0] {
            for latency in [0.0, 0.0123, 0.05] {
                let (frames, moves) = play_for(
                    &app,
                    30.0,
                    Duration::from_secs_f64(buffer),
                    Duration::from_secs_f64(latency),
                )?;
                // Sixteenths at 100 bpm: 6.67 moves a second. The first frame
                // is not a move, and neither is the last wake-up.
                assert!(moves >= 190, "{moves} moves at {buffer} s buffers");
                assert!(
                    frames <= moves + 2,
                    "{frames} frames for {moves} moves at {buffer} s buffers, latency {latency}"
                );
            }
        }
        Ok(())
    }

    // ---- the sound output --------------------------------------------------

    #[test]
    fn the_app_opens_the_sound_output_at_the_default_tempo() {
        let host = fake::host([Ok(fake::output())]);
        let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
        assert_eq!(
            host.borrow().open_attempts,
            vec![Model::default().bpm.bpm()]
        );
        assert!(app.audio.has_output());
        assert!(app.audio.error().is_none());
        assert!(app.audio.notice().is_none());
    }

    #[test]
    fn without_a_sound_output_the_window_says_why() {
        let app = silent();
        assert!(!app.audio.has_output());
        assert_eq!(
            app.audio.notice().as_deref(),
            Some("No sound: no audio output device available. You can still edit patterns.")
        );
    }

    #[test]
    fn the_first_frame_sends_everything_and_later_frames_nothing() -> Result<(), Box<dyn Error>> {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        let sent = calls(&output);
        assert_eq!(sent.len(), 3);
        let expected = harness.state().model.pattern();
        assert!(matches!(
            sent.first(),
            Some(Call::Arrangement(arrangement)) if *arrangement.pattern() == expected
        ));
        assert_eq!(sent.get(1), Some(&Call::Tempo(100)));
        assert_eq!(sent.get(2), Some(&Call::Master(StripSettings::NEUTRAL)));
        // The sounds are made at the output's rate (44.1 kHz here).
        let arrangements: Vec<&Arrangement> = sent.iter().filter_map(Call::arrangement).collect();
        assert_eq!(arrangements.len(), 1);
        let arrangement = arrangements.first().ok_or("no arrangement")?;
        let ride = arrangement.sound(0).ok_or("no sound")?;
        assert_eq!(*ride, builtin_sound(Instrument::Ride, 0, 44_100));

        harness.step();
        harness.step();
        assert_eq!(calls(&output).len(), 3);
        Ok(())
    }

    #[test]
    fn editing_sends_only_what_changed() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        // A tempo change sends the tempo and nothing else, however the model
        // came to change.
        harness.state_mut().model.bpm = tempo(133);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Tempo(133)]);
        output.borrow_mut().calls.clear();

        // A pattern change sends the pattern, built for the new tempo.
        harness.get_by_label("Track 2 step 3: rest").click();
        harness.step();
        harness.step();
        let sent = calls(&output);
        assert_eq!(sent.len(), 1);
        let expected = harness.state().model.pattern();
        assert!(matches!(
            sent.first(),
            Some(Call::Arrangement(arrangement)) if *arrangement.pattern() == expected
        ));
        output.borrow_mut().calls.clear();

        // A master change sends the master settings.
        harness.state_mut().model.master.set_eq(3, 0, -3);
        harness.step();
        assert_eq!(
            calls(&output),
            vec![Call::Master(StripSettings::new(
                1.0,
                EqSettings::new(3.0, 0.0, -3.0)
            ))]
        );
    }

    #[test]
    fn a_strip_change_sends_only_that_strip_not_an_arrangement() -> Result<(), Box<dyn Error>> {
        let (app, output, _host) = with_quieter_ride()?;
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        // A drag on a track's volume slider.
        harness
            .get_by_label("Track 2 volume")
            .set_value_accesskit(50.0);
        harness.step();
        harness.step();
        let expected = StripSettings::new(0.25, EqSettings::FLAT);
        assert_eq!(calls(&output), vec![Call::TrackStrip(1, expected)]);
        assert!(!is_pending(harness.state()));
        output.borrow_mut().calls.clear();

        // The master's volume and equalizer too.
        harness
            .get_by_label("Master volume")
            .set_value_accesskit(0.0);
        harness.step();
        harness.step();
        assert_eq!(
            calls(&output),
            vec![Call::Master(StripSettings::new(0.0, EqSettings::FLAT))]
        );
        output.borrow_mut().calls.clear();

        // A track's equalizer, set from the folded-away section.
        harness.get_by_label("Track 1 equalizer").click();
        harness.run();
        output.borrow_mut().calls.clear();
        harness
            .get_by_label("Track 1 equalizer high")
            .set_value_accesskit(-4.0);
        harness.step();
        harness.step();
        // The ride starts at volume 80, and the gain is the square of that.
        let shaped = StripSettings::new(0.8 * 0.8, EqSettings::new(0.0, 0.0, -4.0));
        assert_eq!(calls(&output), vec![Call::TrackStrip(0, shaped)]);
        Ok(())
    }

    #[test]
    fn a_new_arrangement_carries_every_strip_and_clears_the_pending_ones()
    -> Result<(), Box<dyn Error>> {
        let (mut app, output, _host) = with_quieter_ride()?;
        app.send_changes();
        // A strip on its own that the audio thread has no room for waits.
        app.model.rows.get_mut(2).ok_or("no row")?.strip =
            StripChoice::new(60, syzygy::model::EqChoice::new(1, 2, 3));
        let expected = StripSettings::new(0.36, EqSettings::new(1.0, 2.0, 3.0));
        output.borrow_mut().queue = Queue::Full(1);
        assert!(app.send_changes());
        assert!(is_pending(&app));
        output.borrow_mut().calls.clear();
        // Then the pattern changes too.
        app.model.remove_row(3);
        app.send_changes();
        let sent = calls(&output);
        assert_eq!(sent.len(), 1);
        let arrangement = sent
            .first()
            .and_then(Call::arrangement)
            .ok_or("no arrangement")?;
        assert_eq!(arrangement.strip(2), expected);
        // The ride keeps its volume of 80, and the gain is the square of that.
        assert_eq!(
            arrangement.strip(0),
            StripSettings::new(0.8 * 0.8, EqSettings::FLAT)
        );
        // The arrangement made the separate strip command unnecessary.
        assert!(
            sent.iter()
                .all(|call| !matches!(call, Call::TrackStrip(..)))
        );
        assert!(!is_pending(&app));
        Ok(())
    }

    #[test]
    fn a_warning_about_a_sound_that_was_refused_and_then_undone_does_not_stay()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        let chosen = app.model.rows.first().ok_or("no row")?.sound.clone();
        // A file that is not there, as a Redo brings it back: the arrangement
        // with its stand-in is built, and the audio thread has no room for it.
        let missing = directory.path().join("missing.wav");
        app.model.set_sound(0, SoundChoice::Custom(missing));
        output.borrow_mut().queue = Queue::Full(1);
        assert!(app.send_changes());
        assert!(status_text(&app)?.contains("using the default sound instead"));
        assert!(matches!(app.sounds, Sounds::StandIn(_)));

        // Undone before it was taken: the model is what the audio thread has.
        app.model.set_sound(0, chosen);
        assert!(!app.send_changes());
        assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
        assert!(app.status.is_none());
        assert_eq!(app.sounds, Sounds::AsChosen);
        assert!(!is_pending(&app));
        Ok(())
    }

    #[test]
    fn a_restored_pattern_is_given_to_the_audio_thread_whole() {
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        // The same pattern as the one that is playing: nothing differs.
        app.recovered = Some(app.model.clone());
        app.settle_offer(Offer::Restore);
        app.send_changes();
        assert!(matches!(
            calls(&output).as_slice(),
            [Call::Arrangement(_), Call::Tempo(_), Call::Master(_)]
        ));
    }

    #[test]
    fn a_track_that_is_gone_leaves_no_strip_to_send_and_a_refused_strip_is_retried()
    -> Result<(), Box<dyn Error>> {
        let (mut app, output, _host) = with_sound();
        app.send_changes();
        output.borrow_mut().calls.clear();
        // A track that is gone has no strip to send: the arrangement without it is all.
        app.model.remove_row(3);
        app.send_changes();
        assert!(matches!(calls(&output).as_slice(), [Call::Arrangement(_)]));
        assert!(!is_pending(&app));
        output.borrow_mut().calls.clear();

        // A full queue keeps the strip pending for the next frame.
        app.model.rows.first_mut().ok_or("no row")?.strip.volume = 10;
        output.borrow_mut().queue = Queue::Full(1);
        app.send_changes();
        assert!(is_pending(&app));
        app.send_changes();
        assert_eq!(calls(&output).len(), 1);
        assert!(!is_pending(&app));
        Ok(())
    }

    #[test]
    fn a_full_queue_is_retried_on_the_next_frame() {
        let (mut app, output, _host) = with_sound();
        // The audio thread is behind for the first command.
        output.borrow_mut().queue = Queue::Full(1);
        app.send_changes();
        assert_eq!(calls(&output).len(), 0);
        assert!(!has_arrangement(&app));
        // Not an error the user needs to see.
        assert!(app.audio.error().is_none());
        app.send_changes();
        let sent = calls(&output);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(has_arrangement(&app));
    }

    #[test]
    fn a_refused_tempo_or_equalizer_does_not_lose_the_arrangement() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        harness.state_mut().model.bpm = tempo(90);
        output.borrow_mut().queue = Queue::Full(1);
        harness.step();
        assert!(is_pending(harness.state()));
        harness.step();
        assert_eq!(calls(&output), vec![Call::Tempo(90)]);
        output.borrow_mut().calls.clear();

        harness.state_mut().model.master.set_eq(1, 1, 1);
        output.borrow_mut().queue = Queue::Full(1);
        harness.step();
        assert!(is_pending(harness.state()));
        harness.step();
        assert_eq!(
            calls(&output),
            vec![Call::Master(StripSettings::new(
                1.0,
                EqSettings::new(1.0, 1.0, 1.0)
            ))]
        );
    }

    #[test]
    fn a_real_audio_error_shows_in_the_banner() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        output.borrow_mut().queue = Queue::Broken;
        harness.state_mut().audio.forget_arrangement();
        harness.step();
        harness.step();
        harness.get_by_label_contains("no audio output device available");
    }

    // ---- play, stop and the readout ---------------------------------------

    #[test]
    fn the_play_button_toggles_playback() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        harness.get_by_label("Play").click();
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);

        // The audio thread started: the button now stops.
        output.borrow_mut().playing = true;
        harness.step();
        harness.get_by_label("Stop").click();
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
    }

    /// A window whose app listens to a menu that sends through the returned sender.
    fn with_menu() -> (
        Harness<'static, DrumApp>,
        std::sync::mpsc::Sender<MenuAction>,
        SharedOutput,
        SharedHost,
    ) {
        let (app, output, host) = with_sound();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut harness = harness_for(app.with_menu_events(receiver));
        harness.step();
        output.borrow_mut().calls.clear();
        (harness, sender, output, host)
    }

    #[test]
    fn a_menu_choice_plays_and_stops_like_the_button() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, output, _host) = with_menu();
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        output.borrow_mut().playing = true;
        menu.send(MenuAction::TogglePlay)?;
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play, Call::Stop]);
        Ok(())
    }

    #[test]
    fn menu_choices_ask_for_the_same_files_as_the_buttons() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, _output, host) = with_menu();
        for action in [
            MenuAction::SaveAs,
            MenuAction::Open,
            MenuAction::ExportMidi,
            MenuAction::ExportWav,
            MenuAction::ExportOverview,
        ] {
            menu.send(action)?;
        }
        harness.step();
        assert_eq!(
            host.borrow().asked,
            vec![
                FileRequest::SavePattern,
                FileRequest::OpenPattern,
                FileRequest::ExportMidi,
                FileRequest::ExportWav,
                FileRequest::ExportOverview
            ]
        );
        Ok(())
    }

    #[test]
    fn a_menu_choice_saves_to_the_chosen_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut harness, menu, _output, host) = with_menu();
        let path = directory.path().join("from-menu.json");
        answer(&host, path.clone());
        menu.send(MenuAction::SaveAs)?;
        harness.step();
        assert!(path.exists());
        Ok(())
    }

    #[test]
    fn the_help_item_opens_the_project_page_in_a_browser() -> Result<(), Box<dyn Error>> {
        let (mut harness, menu, _output, _host) = with_menu();
        menu.send(MenuAction::OpenWebsite)?;
        harness.step();
        let opened = harness.output().platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == WEBSITE),
        );
        assert!(opened);
        Ok(())
    }

    #[test]
    fn a_menu_without_events_leaves_the_window_alone() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        assert!(calls(&output).iter().all(|call| *call != Call::Play));
    }

    #[test]
    fn space_toggles_playback_unless_typing() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        harness.key_press(egui::Key::Space);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);

        // While a text field has the focus, Space is a space.
        harness.get_by_label("Track 1 notation").click();
        harness.step();
        harness.key_press(egui::Key::Space);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);
    }

    /// The label of the Play button: "Stop" while the output says it plays.
    fn play_button(harness: &Harness<'static, DrumApp>) -> Option<&'static str> {
        ["Play", "Stop"]
            .into_iter()
            .find(|label| harness.query_by_label(label).is_some())
    }

    /// A window whose output is playing (or not), with the first frame done and the calls cleared.
    fn transport_harness(playing: bool) -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
        let (app, output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().playing = playing;
        harness.step();
        output.borrow_mut().calls.clear();
        (harness, output, host)
    }

    #[test]
    fn a_stop_dropped_by_a_full_queue_is_delivered_on_the_next_frame() {
        let (mut harness, output, _host) = transport_harness(true);
        output.borrow_mut().queue = Queue::Full(1);
        harness.get_by_label("Stop").click();
        harness.step();
        // Dropped: nothing arrived, and nothing is said about it.
        assert_eq!(calls(&output).len(), 0);
        assert!(harness.state().audio.error().is_none());
        // The button still tells the truth: the audio is playing.
        assert_eq!(play_button(&harness), Some("Stop"));
        // The next frame sends it again.
        harness.step();
        assert_eq!(calls(&output), vec![Call::Stop]);
        assert_eq!(
            play_button(&harness),
            Some("Stop"),
            "until the audio has stopped"
        );
        // Once the audio has stopped there is nothing left to send.
        output.borrow_mut().playing = false;
        harness.step();
        harness.step();
        assert_eq!(calls(&output), vec![Call::Stop]);
        assert_eq!(play_button(&harness), Some("Play"));
        assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
    }

    #[test]
    fn a_play_dropped_by_a_full_queue_is_delivered_on_the_next_frame() {
        let (mut harness, output, _host) = transport_harness(false);
        output.borrow_mut().queue = Queue::Full(1);
        harness.get_by_label("Play").click();
        harness.step();
        assert_eq!(calls(&output).len(), 0);
        assert_eq!(play_button(&harness), Some("Play"));
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);
        // Delivered once: it is not sent again while the audio thread picks it up.
        output.borrow_mut().playing = true;
        harness.step();
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);
        assert_eq!(play_button(&harness), Some("Stop"));
    }

    #[test]
    fn a_command_that_keeps_being_dropped_is_sent_again_only_every_fifty_milliseconds() {
        let (mut harness, output, host) = transport_harness(true);
        output.borrow_mut().queue = Queue::Full(3);
        harness.get_by_label("Stop").click();
        harness.step();
        // The first retry is on the next frame, and is refused.
        harness.step();
        assert_eq!(output.borrow().queue, Queue::Full(1));
        // More frames in no time at all do not try again.
        harness.step();
        harness.step();
        assert_eq!(output.borrow().queue, Queue::Full(1));
        // Fifty milliseconds later it does, is refused for the last time, and waits again.
        host.borrow_mut().clock += RETRY_INTERVAL;
        harness.step();
        assert_eq!(output.borrow().queue, Queue::Open);
        assert_eq!(calls(&output), Vec::<Call>::new());
        harness.step();
        assert_eq!(calls(&output), Vec::<Call>::new(), "not yet");
        host.borrow_mut().clock += RETRY_INTERVAL;
        harness.step();
        assert_eq!(calls(&output), vec![Call::Stop]);
    }

    #[test]
    fn a_waiting_command_asks_for_a_frame_without_busy_looping() {
        let app = quiet();
        let waiting = |wait| Activity {
            retrying: Some(wait),
            ..activity(false, None)
        };
        // Due at once: the next frame, which is no sooner than a frame.
        assert_eq!(
            app.repaint_wait(waiting(Duration::ZERO)),
            Some(FRAME_INTERVAL)
        );
        // Due later: then.
        assert_eq!(
            app.repaint_wait(waiting(RETRY_INTERVAL)),
            Some(RETRY_INTERVAL)
        );
        // While playing too, when nothing is drawn for longer than that.
        let playing = |retrying| Activity {
            retrying,
            ..activity(true, None)
        };
        assert_eq!(app.repaint_wait(playing(None)), Some(MAX_WAIT));
        assert_eq!(
            app.repaint_wait(playing(Some(RETRY_INTERVAL))),
            Some(RETRY_INTERVAL)
        );
        assert_eq!(
            app.repaint_wait(playing(Some(Duration::ZERO))),
            Some(FRAME_INTERVAL)
        );
    }

    #[test]
    fn a_dropped_command_is_forgotten_when_the_output_is_lost() {
        let (mut harness, output, _host) = transport_harness(true);
        output.borrow_mut().queue = Queue::Full(5);
        harness.get_by_label("Stop").click();
        harness.step();
        assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
        output.borrow_mut().failed = true;
        harness.step();
        assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
        assert_eq!(calls(&output).len(), 0);
    }

    #[test]
    fn a_command_without_an_output_waits_for_nothing() {
        let mut app = silent();
        app.audio.hold(Command::Play, Instant::now());
        retry_any(&mut app, Instant::now());
        assert!(app.audio.retry_wait(Instant::now()).is_none());
        // Nor does a press with no output start one.
        app.audio
            .send_transport(Command::Play, false, Instant::now());
        assert!(app.audio.retry_wait(Instant::now()).is_none());
    }

    fn save_invalid_draft_before(then: Then, status: &str) -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("practice.json");
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        let playable = app.model.clone();
        assert!(app.save_to(&path));
        app.model.set_notation(0, "Xx?");
        app.ask_first(then, &ctx);
        assert_eq!(app.pending_action(), Some(then));

        app.answer(Answer::Save, &ctx);

        assert_eq!(app.window, Window::Open);
        assert!(app.confirm.is_none());
        assert_eq!(host.borrow().asked, []);
        assert_eq!(row(&app.model, 0)?.notation, "Xx?");
        assert!(app.is_edited());
        assert_eq!(status_text(&app)?, status);
        assert_eq!(storage::load(&path)?, playable);
        Ok(())
    }

    #[test]
    fn saving_an_invalid_draft_does_not_quit() -> Result<(), Box<dyn Error>> {
        save_invalid_draft_before(
            Then::Quit,
            "Saved practice.json, without the invalid text in track 1. \
             Not closing: correct or discard that text",
        )
    }

    #[test]
    fn saving_an_invalid_draft_does_not_open_another_file() -> Result<(), Box<dyn Error>> {
        save_invalid_draft_before(
            Then::Open,
            "Saved practice.json, without the invalid text in track 1. \
             Not opening another pattern: correct or discard that text",
        )
    }

    #[test]
    fn a_save_with_invalid_notation_says_what_it_left_out_and_the_pattern_stays_edited()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("p.json");
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        answer(&host, path.clone());
        assert!(app.save_as(&ctx));
        let status = |app: &DrumApp| app.shown().map(|s| (s.text.clone(), s.is_error));
        assert_eq!(status(&app), Some(("Saved p.json".to_owned(), false)));
        assert!(!app.is_edited());

        // Typing something that is not notation into track 2.
        app.model.set_notation(1, "X..q");
        assert!(app.is_edited());
        assert!(app.save(&ctx));
        assert_eq!(
            status(&app),
            Some((
                "Saved p.json, without the invalid text in track 2".to_owned(),
                false
            ))
        );
        // The save kept the last valid cell, so the text in the field is still unsaved.
        assert!(app.is_edited());
        assert_eq!(app.window_title(), "p.json (edited) — Syzygy");
        // Asking to open another pattern or to quit asks about it first.
        app.ask_first(Then::Open, &ctx);
        assert_eq!(app.pending_action(), Some(Then::Open));
        app.confirm = None;
        app.ask_first(Then::Quit, &ctx);
        assert_eq!(app.pending_action(), Some(Then::Quit));
        app.confirm = None;

        // Two and three tracks are named in words.
        app.model.set_notation(0, "?");
        assert!(app.save(&ctx));
        assert_eq!(
            status(&app).map(|s| s.0),
            Some("Saved p.json, without the invalid text in tracks 1 and 2".to_owned())
        );
        app.model.set_notation(3, "!");
        assert!(app.save(&ctx));
        assert_eq!(
            status(&app).map(|s| s.0),
            Some("Saved p.json, without the invalid text in tracks 1, 2 and 4".to_owned())
        );

        // Writing valid notation again ends it: the next save is plain, and the pattern is clean.
        for track in [0, 1, 3] {
            app.model.set_notation(track, "X...");
        }
        assert!(app.is_edited());
        assert!(app.save(&ctx));
        assert_eq!(status(&app), Some(("Saved p.json".to_owned(), false)));
        assert!(!app.is_edited());
        assert_eq!(app.window_title(), "p.json — Syzygy");
        Ok(())
    }

    #[test]
    fn play_after_autoplay_flag() {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let app = DrumApp::new(Box::new(FakeHost(host))).with_autoplay(true);
        // A new window has sent nothing yet: all of it goes before Play.
        let sent = calls(&output);
        assert!(
            matches!(
                sent.as_slice(),
                [
                    Call::Arrangement(_),
                    Call::Tempo(_),
                    Call::Master(_),
                    Call::Play
                ]
            ),
            "{sent:?}"
        );

        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let _ = DrumApp::new(Box::new(FakeHost(host))).with_autoplay(false);
        assert_eq!(calls(&output).len(), 0);

        // Without sound there is nothing to start, and nothing goes wrong.
        let _ = silent().with_autoplay(true);
        drop(app);
    }

    #[test]
    fn while_playing_the_window_shows_the_beat() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        {
            let mut state = output.borrow_mut();
            state.playing = true;
            state.position = 5.3;
        }
        harness.step();
        harness.get_by_label("Stop");
        harness.get_by_label_contains("Beat 6");
        // Stopped again: the readout goes away.
        output.borrow_mut().playing = false;
        harness.step();
        harness.get_by_label("Play");
        assert!(harness.query_by_label_contains("Beat 6").is_none());
    }

    #[test]
    fn the_beat_shown_is_the_one_heard_one_latency_ago() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        {
            let mut state = output.borrow_mut();
            state.playing = true;
            state.position = 5.3;
        }
        harness.step();
        harness.get_by_label_contains("Beat 6");
        // One second at 100 bpm is 1.67 beats: what is heard is at beat 3.63.
        output.borrow_mut().latency = Some(Duration::from_secs(1));
        harness.step();
        harness.get_by_label_contains("Beat 4");
        assert!(harness.query_by_label_contains("Beat 6").is_none());
        // More latency than playing time: still at the start, never negative.
        output.borrow_mut().latency = Some(Duration::from_secs(60));
        harness.step();
        harness.get_by_label_contains("Beat 1");
    }

    #[test]
    fn the_output_latency_is_shown_once_known() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        assert!(harness.query_by_label_contains("Output latency").is_none());
        output.borrow_mut().latency = Some(Duration::from_micros(5_300));
        harness.step();
        harness.get_by_label("Output latency 5.3 ms");
        // A lost output no longer says anything about the latency.
        output.borrow_mut().failed = true;
        harness.step();
        assert!(harness.query_by_label_contains("Output latency").is_none());
    }

    #[test]
    fn pressing_play_keeps_the_window_looking_for_a_quarter_second() {
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        assert!(harness.state().settle_until.is_none());

        harness.get_by_label("Play").click();
        harness.step();
        assert!(harness.state().settle_until.is_some());

        // Still settling after 100 ms, over after 300 ms.
        fake::advance(&host, Duration::from_millis(100));
        harness.step();
        assert!(harness.state().settle_until.is_some());
        fake::advance(&host, Duration::from_millis(200));
        harness.step();
        assert!(harness.state().settle_until.is_none());
    }

    #[test]
    fn without_an_output_a_new_one_is_looked_for_once_a_second_but_standing_still_is_not() {
        let app = silent();
        let searching = Activity {
            searching: true,
            ..activity(false, None)
        };
        assert_eq!(app.repaint_wait(searching), Some(RECONNECT_INTERVAL));
        assert_eq!(app.repaint_wait(activity(false, None)), None);
    }

    // ---- losing the sound device ------------------------------------------

    /// Plays on a fake output that then goes away, with `spare` outputs queued to replace it.
    fn lost_device(
        spares: Vec<Result<SharedOutput, String>>,
    ) -> (Harness<'static, DrumApp>, SharedOutput, SharedHost) {
        let output = fake::output();
        let host = fake::host([Ok(Rc::clone(&output))]);
        let app = DrumApp::new(Box::new(FakeHost(Rc::clone(&host))));
        let mut harness = harness_for(app);
        harness.step();
        {
            let mut state = output.borrow_mut();
            state.playing = true;
            state.failed = true;
        }
        host.borrow_mut().outputs.extend(spares);
        (harness, output, host)
    }

    #[test]
    fn a_lost_device_shows_a_warning_and_stops_pretending_to_play() {
        let (mut harness, output, _host) = lost_device(vec![]);
        harness.step();
        harness.get_by_label_contains("Audio device was lost");
        // The dead output still says it is playing; the window does not believe it.
        harness.get_by_label("Play");
        assert!(harness.query_by_label_contains("Beat").is_none());

        // Neither Play nor edits are sent into the dead output.
        let before = calls(&output).len();
        harness.get_by_label("Play").click();
        harness.step();
        harness.state_mut().model.bpm = tempo(150);
        harness.step();
        assert_eq!(calls(&output).len(), before);
    }

    #[test]
    fn a_lost_device_is_replaced_and_gets_everything_again() {
        let fresh = fake::output();
        let (mut harness, _old, host) = lost_device(vec![Ok(Rc::clone(&fresh))]);
        let initial = harness.state().model.bpm.bpm();
        let changed = if initial == 133 { 100 } else { 133 };
        harness.state_mut().model.bpm = tempo(changed);
        harness.step();
        assert_eq!(host.borrow().open_attempts, [initial, changed]);
        // The warning is gone and the new output has the pattern, tempo and equalizer.
        harness.step();
        assert!(
            harness
                .query_by_label_contains("Audio device was lost")
                .is_none()
        );
        let sent = calls(&fresh);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(matches!(sent.first(), Some(Call::Arrangement(_))));
        assert_eq!(sent.get(1), Some(&Call::Tempo(changed)));
        assert!(matches!(sent.get(2), Some(Call::Master(_))));
        assert!(harness.state().audio.error().is_none());
        // It starts stopped.
        harness.get_by_label("Play");
    }

    #[test]
    fn reconnecting_is_tried_at_most_once_a_second() {
        let (mut harness, _old, host) = lost_device(vec![]);
        // The device does not come back: the first frame tries once, the next ones wait.
        for _ in 0..5 {
            harness.step();
        }
        assert_eq!(host.borrow().open_attempts.len(), 2);
        fake::advance(&host, Duration::from_millis(900));
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 2);
        fake::advance(&host, Duration::from_millis(100));
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 3);
        // The warning stays while there is no device.
        harness.get_by_label_contains("Audio device was lost");

        // When the device returns, the next attempt takes it.
        let fresh = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&fresh)));
        fake::advance(&host, Duration::from_secs(1));
        harness.step();
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 4);
        assert!(
            harness
                .query_by_label_contains("Audio device was lost")
                .is_none()
        );
        assert_eq!(calls(&fresh).len(), 3);
    }

    // ---- files -------------------------------------------------------------

    fn answer(host: &SharedHost, path: PathBuf) {
        host.borrow_mut().answers.push_back(path);
    }

    #[test]
    fn the_file_buttons_ask_for_the_right_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();

        let saved = harness.state().model.clone();
        let save = directory.path().join("kept.json");
        answer(&host, save.clone());
        harness.get_by_label("Save as…").click();
        harness.run();
        assert!(save.exists());
        harness.get_by_label("Saved kept.json");

        // Changing the model and opening the saved file brings the old one
        // back, once the unsaved change has been given up.
        harness.state_mut().model.cycle_step(0, 1);
        answer(&host, save);
        harness.get_by_label("Open…").click();
        harness.run();
        harness.get_by_label("Discard changes").click();
        harness.run();
        assert_eq!(harness.state().model, saved);
        harness.get_by_label("Opened kept.json");

        let midi = directory.path().join("beat.mid");
        answer(&host, midi.clone());
        harness.get_by_label("Export MIDI…").click();
        harness.run();
        fake::run_jobs(&host);
        harness.run();
        assert!(std::fs::read(&midi)?.starts_with(b"MThd"));

        let wav = directory.path().join("beat.wav");
        answer(&host, wav.clone());
        harness.get_by_label("Export WAV…").click();
        harness.run();
        fake::run_jobs(&host);
        harness.run();
        assert!(std::fs::read(&wav)?.starts_with(b"RIFF"));

        let svg = directory.path().join("beat.svg");
        answer(&host, svg.clone());
        harness.get_by_label("Export overview…").click();
        harness.run();
        fake::run_jobs(&host);
        harness.run();
        assert!(std::fs::read_to_string(&svg)?.starts_with("<?xml"));
        harness.get_by_label("Exported beat.svg");

        assert_eq!(
            host.borrow().asked,
            vec![
                FileRequest::SavePattern,
                FileRequest::OpenPattern,
                FileRequest::ExportMidi,
                FileRequest::ExportWav,
                FileRequest::ExportOverview
            ]
        );
        Ok(())
    }

    #[test]
    fn cancelling_a_dialog_changes_nothing() {
        let (app, output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();
        output.borrow_mut().calls.clear();
        for button in ["Open…", "Save as…", "Export MIDI…", "Export WAV…"] {
            harness.get_by_label(button).click();
            harness.run();
        }
        assert_eq!(host.borrow().asked.len(), 4);
        assert!(harness.state().status.is_none());
        assert_eq!(calls(&output).len(), 0);
    }

    #[test]
    fn choosing_load_wav_asks_for_a_file_and_uses_it() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let sound = write_wav(directory.path(), "mine.wav")?;
        let (app, output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();
        output.borrow_mut().calls.clear();

        // Cancelled first: nothing changes.
        let original = row(&harness.state().model, 1)?.sound.clone();
        harness.get_by_label("Track 2 sound").click();
        harness.run();
        harness.get_by_label("Load WAV…").click();
        harness.run();
        assert_eq!(calls(&output).len(), 0);
        assert_eq!(row(&harness.state().model, 1)?.sound, original);

        // Then a file: the track plays it, and the new sounds are sent.
        answer(&host, sound.clone());
        harness.get_by_label("Track 2 sound").click();
        harness.run();
        harness.get_by_label("Load WAV…").click();
        harness.run();
        harness.run();
        assert_eq!(
            row(&harness.state().model, 1)?.sound,
            SoundChoice::Custom(sound)
        );
        let sent = calls(&output);
        assert_eq!(sent.len(), 1);
        harness.get_by_label("Track 2 sound");
        assert_eq!(host.borrow().asked, vec![FileRequest::LoadSound; 2]);
        Ok(())
    }

    #[test]
    fn a_held_space_bar_toggles_only_once() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        output.borrow_mut().calls.clear();

        // Down and held: the second press without a release is a repeat.
        harness.key_down(egui::Key::Space);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);
        output.borrow_mut().playing = true;
        harness.key_down(egui::Key::Space);
        harness.step();
        assert_eq!(calls(&output), vec![Call::Play]);
    }

    /// Pressing or letting go of the mouse button at `pos`.
    fn mouse_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Pressing the space bar.
    fn space_bar() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// That the first track was muted, and that the audio output heard of it before Play.
    fn assert_muted_before_play(
        harness: &Harness<'_, DrumApp>,
        output: &SharedOutput,
    ) -> Result<(), Box<dyn Error>> {
        let sent = calls(output);
        let muted = sent
            .iter()
            .position(|call| matches!(call, Call::TrackStrip(0, _)))
            .ok_or("the mute was not sent")?;
        let played = sent
            .iter()
            .position(|call| *call == Call::Play)
            .ok_or("Play was not sent")?;
        assert!(muted < played, "{sent:?}");
        let rows = &harness.state().model.rows;
        assert!(rows.first().is_some_and(|row| row.muted));
        Ok(())
    }

    #[test]
    fn a_track_muted_in_the_frame_of_play_is_muted_before_play() -> Result<(), Box<dyn Error>> {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        harness.step();
        output.borrow_mut().calls.clear();

        // The harness gives every queued event a frame of its own, so these
        // are put into the frames by hand: the button is pressed in one, and
        // let go in the next, the one in which the space bar is pressed too.
        let pos = harness.get_by_label("Track 1 mute").rect().center();
        let events = &mut harness.input_mut().events;
        events.extend([egui::Event::PointerMoved(pos), mouse_button(pos, true)]);
        harness.step();
        assert_eq!(calls(&output), Vec::new());
        let events = &mut harness.input_mut().events;
        events.extend([mouse_button(pos, false), space_bar()]);
        harness.step();
        assert_muted_before_play(&harness, &output)
    }

    #[test]
    fn a_track_muted_in_the_frame_that_tries_play_again_is_muted_before_play()
    -> Result<(), Box<dyn Error>> {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        harness.step();
        harness.step();
        output.borrow_mut().calls.clear();

        // The space bar while the Mute button is held down: the audio thread
        // does not take Play, so it waits for the next frame.
        let pos = harness.get_by_label("Track 1 mute").rect().center();
        output.borrow_mut().queue = Queue::Full(1);
        harness.input_mut().events.extend([
            egui::Event::PointerMoved(pos),
            mouse_button(pos, true),
            space_bar(),
        ]);
        harness.step();
        assert!(harness.state().audio.retry_wait(Instant::now()).is_some());
        assert_eq!(calls(&output), Vec::new());

        // The button is let go in the frame that tries Play again.
        harness.input_mut().events.push(mouse_button(pos, false));
        harness.step();
        assert!(harness.state().audio.retry_wait(Instant::now()).is_none());
        assert_muted_before_play(&harness, &output)
    }

    #[test]
    fn a_menu_choice_is_ignored_while_the_quit_question_is_up() {
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        app.model.cycle_step(0, 1);
        app.perform(MenuAction::Quit, &ctx, Instant::now());
        for action in [MenuAction::Open, MenuAction::Save, MenuAction::ExportMidi] {
            app.perform(action, &ctx, Instant::now());
        }
        assert_eq!(app.pending_action(), Some(Then::Quit));
        assert_eq!(host.borrow().asked, []);
    }

    #[test]
    fn a_menu_choice_is_ignored_while_the_recovery_offer_is_up() {
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        app.recovered = Some(Model::default());
        for action in [
            MenuAction::Save,
            MenuAction::SaveAs,
            MenuAction::ExportWav,
            MenuAction::ExportOverview,
            MenuAction::TogglePlay,
        ] {
            app.perform(action, &ctx, Instant::now());
        }
        assert_eq!(host.borrow().asked, []);
        assert!(app.settle_until.is_none());
    }

    #[test]
    fn exporting_wav_with_every_track_muted_is_refused() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("quiet.wav");
        let (mut app, host) = quiet_with_host();
        for row in &mut app.model.rows {
            row.muted = true;
        }
        export(&mut app, &host, MenuAction::ExportWav, &path);
        assert!(!path.exists());
        assert_eq!(
            status_text(&app)?,
            "Could not export quiet.wav: every track is muted or not soloed"
        );
        Ok(())
    }

    #[test]
    fn dialogs_propose_the_name_and_folder_of_the_open_file() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("seven.json");
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        app.perform(MenuAction::SaveAs, &ctx, Instant::now());
        assert!(app.save_to(&path));
        app.perform(MenuAction::ExportMidi, &ctx, Instant::now());
        app.run_sound_dialog(0);
        let proposed: Vec<_> = host
            .borrow()
            .suggested
            .iter()
            .map(|proposed| (proposed.name.clone(), proposed.folder.clone()))
            .collect();
        let folder = Some(directory.path().to_owned());
        assert_eq!(
            proposed,
            [
                (Some("pattern.json".to_owned()), None),
                (Some("seven.mid".to_owned()), folder.clone()),
                (None, folder),
            ]
        );
        Ok(())
    }

    #[test]
    fn a_sound_file_restored_after_failing_is_used_at_every_rate() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, host) = quiet_with_host();
        app.set_custom_sound(0, directory.path().join("hit.wav"));
        assert_eq!(
            app.resolve_arrangement(44_100, Which::EveryTrack).1.len(),
            1
        );
        write_wav(directory.path(), "hit.wav")?;
        let exported = directory.path().join("loop.wav");
        export(&mut app, &host, MenuAction::ExportWav, &exported);
        assert!(exported.exists());
        for rate in [44_100, EXPORT_SAMPLE_RATE] {
            let (arrangement, problems) = app.resolve_arrangement(rate, Which::EveryTrack);
            assert_eq!(problems, Vec::new());
            let fallback = builtin_sound(Instrument::Ride, 0, rate);
            let ride = arrangement.sound(0).ok_or("no sound")?;
            assert!(!ride.is_same(&fallback));
        }
        Ok(())
    }

    /// A window with an export of `name` in `directory` started and not yet run.
    fn exporting(directory: &Path, name: &str) -> (Harness<'static, DrumApp>, SharedHost) {
        let (app, host) = quiet_with_host();
        let mut harness = harness_for(app);
        harness.run();
        answer(&host, directory.join(name));
        harness.get_by_label("Export MIDI…").click();
        harness.run();
        assert_eq!(host.borrow().jobs.len(), 1);
        (harness, host)
    }

    #[test]
    fn closing_during_an_export_waits_for_it() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut harness, host) = exporting(directory.path(), "late.mid");
        press_close(&mut harness);
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        harness.run();
        harness.get_by_label("Closing when the export has finished…");

        // Asking again keeps waiting.
        press_close(&mut harness);
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));

        fake::run_jobs(&host);
        harness.step();
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(harness.state().window, Window::Closing);
        assert!(directory.path().join("late.mid").exists());
        // The close that the app sent is let through.
        press_close(&mut harness);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        Ok(())
    }

    #[test]
    fn a_failed_export_keeps_the_window_that_waited_for_it_open() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut harness, host) = exporting(directory.path(), "never.mid");
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .perform(MenuAction::Quit, &ctx, Instant::now());
        harness.step();
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        // The job is dropped without running: the export failed, so the
        // window stays open and says so.
        host.borrow_mut().jobs.clear();
        harness.step();
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(harness.state().window, Window::Open);
        assert_eq!(
            status_text(harness.state())?,
            "The export stopped before it was finished"
        );
        Ok(())
    }

    #[test]
    fn a_change_made_while_waiting_to_close_is_asked_about() -> Result<(), Box<dyn Error>> {
        use eframe::App as _;
        let directory = tempfile::tempdir()?;
        let recovery = directory.path().join("recovery.json");
        let (mut harness, host) = exporting(directory.path(), "late.mid");
        harness.state_mut().recovery_path = Some(recovery.clone());
        // Changes are asked about first; only then is the export waited for.
        harness.state_mut().model.cycle_step(0, 1);
        press_close(&mut harness);
        harness.run();
        harness.get_by_label("Discard changes").click();
        harness.run();
        assert!(matches!(
            harness.state().window,
            Window::ClosingAfterExport(_)
        ));
        // What was given up is not kept if the system ends the app now.
        harness.state_mut().on_exit();
        assert!(!recovery.exists());
        // A later change is.
        harness.state_mut().model.cycle_step(0, 1);
        harness.state_mut().on_exit();
        assert!(recovery.exists());

        fake::run_jobs(&host);
        harness.run();
        assert_eq!(harness.state().window, Window::Open);
        assert_eq!(harness.state().pending_action(), Some(Then::Quit));
        harness.get_by_label("Unsaved changes");
        Ok(())
    }

    #[test]
    fn an_edit_in_the_frame_an_export_ends_is_asked_about() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut harness, host) = exporting(directory.path(), "late.mid");
        press_close(&mut harness);
        harness.run();
        harness.get_by_label("Track 1 notation").focus();
        harness.run();
        assert!(matches!(
            harness.state().window,
            Window::ClosingAfterExport(_)
        ));
        let before = harness.state().model.clone();
        harness
            .input_mut()
            .events
            .push(egui::Event::Text("x".to_owned()));
        fake::run_jobs(&host);
        harness.step();
        assert_ne!(harness.state().model, before);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(harness.state().pending_action(), Some(Then::Quit));
        harness.run();
        harness.get_by_label("Unsaved changes");
        Ok(())
    }

    #[test]
    fn opening_another_file_while_waiting_to_close_keeps_the_window() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let (mut harness, host) = exporting(directory.path(), "late.mid");
        let ctx = harness.ctx.clone();
        press_close(&mut harness);
        harness
            .state_mut()
            .perform(MenuAction::Open, &ctx, Instant::now());
        fake::run_jobs(&host);
        harness.step();
        assert_eq!(harness.state().window, Window::Open);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        Ok(())
    }

    #[test]
    fn a_pattern_the_exporter_refuses_shows_the_reason() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("never.mid");
        let result = export_file(&path, Some(Beats::from_integer(1)), |_| {
            Err(ExportError::TooLong)
        });
        assert!(!path.exists());
        assert_eq!(
            result,
            Err(
                "Could not export never.mid: the pattern is too long or too dense to export"
                    .to_owned()
            )
        );
        Ok(())
    }

    #[test]
    fn saving_to_an_unwritable_place_is_an_error() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = silent();
        // A directory cannot be written as a file.
        assert!(!app.save_to(directory.path()));
        assert!(status_text(&app)?.starts_with("Could not save"));
        assert_eq!(app.shown().map(|s| s.is_error), Some(true));
        assert!(app.save_point.path().is_none());
        Ok(())
    }

    // ---- unsaved changes -----------------------------------------------------

    /// The file holds the last valid cell, so typing exactly that again leaves
    /// nothing to save.
    #[test]
    fn correcting_invalid_text_to_what_was_saved_leaves_nothing_to_save()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        let cell = app.model.rows.first().ok_or("no row")?.cell.to_string();
        app.model.set_notation(0, "Xq");
        assert!(app.save_to(&directory.path().join("p.json")));
        assert!(app.is_edited());
        app.model.set_notation(0, &cell);
        assert!(!app.is_edited());
        Ok(())
    }

    /// The recovered pattern is in no file, even when it says the same as the
    /// pattern a new window starts with.
    #[test]
    fn a_restored_pattern_like_the_starting_one_is_still_edited() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let mut app = quiet();
        app.recovered = Some(app.model.clone());
        app.settle_offer(Offer::Restore);
        assert!(app.is_edited());
        assert_eq!(app.window_title(), "Untitled (edited) — Syzygy");
        assert!(app.save_to(&directory.path().join("p.json")));
        assert!(!app.is_edited());
        Ok(())
    }

    /// The commands the last frame sent to the window.
    fn window_commands(harness: &Harness<'static, DrumApp>) -> Vec<egui::ViewportCommand> {
        harness
            .output()
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map_or_else(Vec::new, |output| output.commands.clone())
    }

    /// Asks the window to close, as its close button does.
    fn press_close(harness: &mut Harness<'static, DrumApp>) {
        harness
            .input_mut()
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        harness.step();
    }

    #[test]
    fn a_pattern_is_edited_once_it_differs_from_the_saved_one() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("kept.json");
        let (mut app, host) = quiet_with_host();
        assert!(!app.is_edited());
        assert_eq!(app.window_title(), "Untitled — Syzygy");

        app.model.cycle_step(0, 1);
        assert!(app.is_edited());
        assert_eq!(app.window_title(), "Untitled (edited) — Syzygy");

        // Changing it back is not an edit any more.
        app.model.cycle_step(0, 1);
        app.model.cycle_step(0, 1);
        app.model.cycle_step(0, 1);
        assert!(!app.is_edited());

        app.model.cycle_step(0, 1);
        answer(&host, path.clone());
        assert!(app.save_as(&egui::Context::default()));
        assert!(!app.is_edited());
        assert_eq!(app.window_title(), "kept.json — Syzygy");
        Ok(())
    }

    #[test]
    fn the_title_is_sent_when_it_changes_and_only_then() {
        // The first frame sends it; an unchanged title is not sent again.
        let mut harness = harness();
        harness.step();
        assert_eq!(harness.state().title, "Untitled — Syzygy");
        assert_eq!(window_commands(&harness), []);
        harness.state_mut().model.cycle_step(0, 1);
        harness.step();
        assert!(
            window_commands(&harness).contains(&egui::ViewportCommand::Title(
                "Untitled (edited) — Syzygy".to_owned()
            ))
        );
    }

    #[test]
    fn save_writes_to_the_current_file_and_asks_only_when_there_is_none()
    -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("kept.json");
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();

        // No file yet: Save asks where, like Save as.
        answer(&host, path.clone());
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(host.borrow().asked, vec![FileRequest::SavePattern]);
        harness.get_by_label("Saved kept.json");

        // Now it knows: no question, and the new text is in the file.
        harness.state_mut().model.cycle_step(0, 1);
        assert!(harness.state().is_edited());
        harness.get_by_label("Save").click();
        harness.run();
        assert_eq!(host.borrow().asked, vec![FileRequest::SavePattern]);
        assert_eq!(storage::load(&path)?, harness.state().model);
        assert!(!harness.state().is_edited());

        // Save as asks again, and moves the current file.
        let other = directory.path().join("other.json");
        answer(&host, other.clone());
        harness.get_by_label("Save as…").click();
        harness.run();
        assert_eq!(harness.state().save_point.path(), Some(other.as_path()));
        Ok(())
    }

    #[test]
    fn cancelling_save_as_or_failing_to_save_keeps_the_edit() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (mut app, host) = quiet_with_host();
        let ctx = egui::Context::default();
        app.model.cycle_step(0, 1);
        assert!(!app.save(&ctx));
        assert!(app.is_edited());
        // A folder cannot be written as a file.
        answer(&host, directory.path().to_owned());
        assert!(!app.save(&ctx));
        assert!(app.is_edited());
        assert!(app.save_point.path().is_none());
        Ok(())
    }

    /// An edited window that has a file, with the question about opening another one on screen.
    fn asking_about_open()
    -> Result<(Harness<'static, DrumApp>, SharedHost, PathBuf), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        // The directory is kept for the whole test run's lifetime by leaking its path.
        let path = directory.keep().join("kept.json");
        let (app, host) = quiet_with_host();
        let mut harness = harness_for(app);
        answer(&host, path.clone());
        harness.get_by_label("Save as…").click();
        harness.run();
        harness.state_mut().model.cycle_step(0, 1);
        host.borrow_mut().asked.clear();
        harness.get_by_label("Open…").click();
        harness.run();
        Ok((harness, host, path))
    }

    #[test]
    fn opening_with_unsaved_changes_asks_first() -> Result<(), Box<dyn Error>> {
        let (harness, host, _path) = asking_about_open()?;
        harness.get_by_label("Unsaved changes");
        harness.get_by_label("Save changes");
        harness.get_by_label("Discard changes");
        harness.get_by_label("Cancel");
        // No file dialog was shown yet.
        assert_eq!(host.borrow().asked, []);
        Ok(())
    }

    #[test]
    fn cancelling_the_question_changes_nothing() -> Result<(), Box<dyn Error>> {
        let (mut harness, host, _path) = asking_about_open()?;
        harness.get_by_label("Cancel").click();
        harness.run();
        assert!(harness.query_by_label("Unsaved changes").is_none());
        assert_eq!(host.borrow().asked, []);
        assert!(harness.state().is_edited());
        Ok(())
    }

    #[test]
    fn discarding_the_changes_goes_on_to_open() -> Result<(), Box<dyn Error>> {
        let (mut harness, host, path) = asking_about_open()?;
        answer(&host, path);
        harness.get_by_label("Discard changes").click();
        harness.run();
        assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
        assert!(!harness.state().is_edited());
        harness.get_by_label("Opened kept.json");
        Ok(())
    }

    #[test]
    fn saving_the_changes_goes_on_to_open() -> Result<(), Box<dyn Error>> {
        let (mut harness, host, path) = asking_about_open()?;
        let edited = harness.state().model.clone();
        let other = path.with_file_name("other.json");
        assert_ne!(storage::load(&path)?, edited);
        storage::save(&other, &four_tracks())?;
        answer(&host, other);
        harness.get_by_label("Save changes").click();
        harness.run();
        // The edit went to the current file, then the dialog asked for the file to open.
        assert_eq!(storage::load(&path)?, edited);
        assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
        harness.get_by_label("Opened other.json");
        Ok(())
    }

    #[test]
    fn a_save_that_fails_keeps_the_question_from_going_on() -> Result<(), Box<dyn Error>> {
        let (mut harness, host, _path) = asking_about_open()?;
        // The current file's folder is gone, so saving fails.
        harness.state_mut().save_point = SavePoint::File {
            path: PathBuf::from("/nonexistent-folder/kept.json"),
            holds: four_tracks(),
        };
        harness.get_by_label("Save changes").click();
        harness.run();
        assert_eq!(host.borrow().asked, []);
        assert!(harness.state().is_edited());
        assert!(harness.query_by_label("Unsaved changes").is_none());
        harness.get_by_label_contains("Could not save kept.json");
        Ok(())
    }

    #[test]
    fn opening_without_changes_does_not_ask() {
        let (app, _output, host) = with_sound();
        let mut harness = harness_for(app);
        harness.run();
        harness.get_by_label("Open…").click();
        harness.run();
        assert!(harness.query_by_label("Unsaved changes").is_none());
        assert_eq!(host.borrow().asked, vec![FileRequest::OpenPattern]);
    }

    #[test]
    fn closing_the_window_with_unsaved_changes_asks_first() {
        let mut harness = harness();
        harness.state_mut().model.cycle_step(0, 1);
        press_close(&mut harness);
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        harness.run();
        harness.get_by_label("Unsaved changes");

        // Cancel: the window stays.
        harness.get_by_label("Cancel").click();
        harness.run();
        assert_eq!(harness.state().window, Window::Open);
        assert!(harness.query_by_label("Unsaved changes").is_none());

        // Discard: the window closes, and the close request that follows is let through.
        press_close(&mut harness);
        harness.run();
        harness.get_by_label("Discard changes").click();
        harness.step();
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(harness.state().window, Window::Closing);
        press_close(&mut harness);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
    }

    #[test]
    fn closing_a_resumed_draft_only_asks_about_new_edits() {
        let mut harness = harness();
        let app = harness.state_mut();
        app.model.set_notation(0, "X?");
        app.save_point = SavePoint::Resumed(app.model.clone());
        press_close(&mut harness);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        assert!(harness.query_by_label("Unsaved changes").is_none());

        harness.state_mut().model.set_notation(0, "X??");
        press_close(&mut harness);
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        harness.run();
        harness.get_by_label("Unsaved changes");
    }

    #[test]
    fn closing_the_window_without_changes_just_closes() {
        let mut harness = harness();
        press_close(&mut harness);
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::CancelClose));
        assert!(harness.query_by_label("Unsaved changes").is_none());
    }

    #[test]
    fn quit_from_the_menu_goes_through_the_same_question() -> Result<(), Box<dyn Error>> {
        let (app, _output, host) = with_sound();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut harness = harness_for(app.with_menu_events(receiver));
        harness.step();
        // Nothing to lose: it closes at once.
        sender.send(MenuAction::Quit)?;
        harness.step();
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));

        // With changes it asks, and Save and then close.
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("last.json");
        let (app, _output, host2) = with_sound();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut harness = harness_for(app.with_menu_events(receiver));
        harness.state_mut().model.cycle_step(0, 1);
        sender.send(MenuAction::Quit)?;
        harness.run();
        assert!(!window_commands(&harness).contains(&egui::ViewportCommand::Close));
        answer(&host2, path.clone());
        harness.get_by_label("Save changes").click();
        harness.step();
        assert!(path.exists());
        assert!(window_commands(&harness).contains(&egui::ViewportCommand::Close));
        assert_eq!(host.borrow().asked, []);
        Ok(())
    }

    #[test]
    fn answering_when_nothing_was_asked_does_nothing() {
        let mut app = quiet();
        app.answer(Answer::Discard, &egui::Context::default());
        assert_eq!(app.window, Window::Open);
    }

    #[test]
    fn space_does_not_play_while_the_question_is_open() -> Result<(), Box<dyn Error>> {
        let (mut harness, _host, _path) = asking_about_open()?;
        harness.key_press(egui::Key::Space);
        harness.step();
        harness.get_by_label("Play");
        Ok(())
    }

    // ---- exports in the background -----------------------------------------

    #[test]
    fn an_export_runs_in_the_background_and_reports_when_it_is_done() -> Result<(), Box<dyn Error>>
    {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("beat.wav");
        let (app, host) = quiet_with_host();
        let mut harness = harness_for(app);
        harness.run();
        answer(&host, path.clone());
        harness.get_by_label("Export WAV…").click();
        harness.run();
        // Handed over to the other thread, which has not run yet.
        harness.get_by_label("Exporting…");
        assert_eq!(host.borrow().jobs.len(), 1);
        assert!(!path.exists());

        // While it runs, the export buttons are off and a second export is not started.
        assert!(
            harness
                .get_by_label("Export WAV…")
                .accesskit_node()
                .is_disabled()
        );
        assert!(
            harness
                .get_by_label("Export MIDI…")
                .accesskit_node()
                .is_disabled()
        );
        let ctx = harness.ctx.clone();
        harness
            .state_mut()
            .perform(MenuAction::ExportMidi, &ctx, Instant::now());
        harness
            .state_mut()
            .perform(MenuAction::ExportWav, &ctx, Instant::now());
        assert_eq!(host.borrow().asked, vec![FileRequest::ExportWav]);
        harness
            .state_mut()
            .perform(MenuAction::ExportOverview, &ctx, Instant::now());
        assert_eq!(host.borrow().asked, vec![FileRequest::ExportWav]);
        assert!(
            harness
                .get_by_label("Export overview…")
                .accesskit_node()
                .is_disabled()
        );

        // The other thread finishes; the next frame shows the result.
        fake::run_jobs(&host);
        harness.run();
        harness.get_by_label("Exported 15 beats to beat.wav");
        assert!(std::fs::read(&path)?.starts_with(b"RIFF"));
        assert!(
            !harness
                .get_by_label("Export WAV…")
                .accesskit_node()
                .is_disabled()
        );
        assert!(harness.state().export.is_none());
        Ok(())
    }

    #[test]
    fn an_export_that_stops_without_a_result_is_reported() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let (app, host) = quiet_with_host();
        let mut harness = harness_for(app);
        harness.run();
        answer(&host, directory.path().join("never.mid"));
        harness.get_by_label("Export MIDI…").click();
        harness.run();
        // The thread dies before it can answer: its job is dropped, never run.
        host.borrow_mut().jobs.clear();
        harness.run();
        harness.get_by_label("The export stopped before it was finished");
        assert!(harness.state().export.is_none());
        Ok(())
    }

    /// What an export that works writes.
    fn write_data(out: &mut BufWriter<File>) -> Result<(), ExportError> {
        Ok(out.write_all(b"data")?)
    }

    #[test]
    fn an_export_job_says_what_it_wrote_or_why_it_could_not() -> Result<(), Box<dyn Error>> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("beat.bin");
        let span = Some(Beats::new(7, 2));
        assert_eq!(
            export_file(&path, span, write_data),
            Ok("Exported 3½ beats to beat.bin".to_owned())
        );
        assert_eq!(std::fs::read(&path)?, b"data");
        // An export that fails half way leaves the old file untouched, and no other file.
        let result = export_file(&path, span, |out| {
            out.write_all(b"half")?;
            Err(ExportError::TooLong)
        });
        assert_eq!(
            result,
            Err(
                "Could not export beat.bin: the pattern is too long or too dense to export"
                    .to_owned()
            )
        );
        assert_eq!(std::fs::read(&path)?, b"data");
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 1);
        // A folder that is not there.
        let missing = directory.path().join("no").join("beat.bin");
        let result = export_file(&missing, span, write_data);
        assert!(
            matches!(&result, Err(text) if text.starts_with("Could not export beat.bin: ")),
            "{result:?}"
        );
        Ok(())
    }

    // ---- no sound output at launch ------------------------------------------

    #[test]
    fn an_output_that_could_not_be_opened_at_launch_is_tried_again_once_a_second() {
        let (app, host) = silent_with_host();
        let mut harness = harness_for(app);
        harness.run();
        assert_eq!(host.borrow().open_attempts.len(), 1);
        harness.get_by_label_contains("no audio output device available");

        fake::advance(&host, Duration::from_millis(900));
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 1);
        fake::advance(&host, Duration::from_millis(100));
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 2);

        // The device is plugged in: the next try takes it, and gives it everything.
        let output = fake::output();
        host.borrow_mut().outputs.push_back(Ok(Rc::clone(&output)));
        fake::advance(&host, Duration::from_secs(1));
        harness.step();
        harness.step();
        assert!(harness.state().audio.has_output());
        assert!(harness.state().audio.error().is_none());
        assert!(harness.query_by_label_contains("No sound").is_none());
        assert_eq!(calls(&output).len(), 3);
        // Working audio is not looked for again.
        fake::advance(&host, Duration::from_secs(5));
        harness.step();
        assert_eq!(host.borrow().open_attempts.len(), 3);
    }

    // ---- what the playhead follows -------------------------------------------

    #[test]
    fn every_track_is_heard_at_its_own_published_position() -> Result<(), Box<dyn Error>> {
        let (mut app, output, _host) = with_sound();
        app.model.set_own_bpm(2, Some(tempo(200)));
        {
            let mut state = output.borrow_mut();
            state.position = 4.0;
            // The third track runs on its own clock; the others have no entry of their own.
            state.track_positions = vec![4.0, 4.0, 6.5];
            state.latency = Some(Duration::from_millis(300));
        }
        let heard = app.heard_position().ok_or("no output")?;
        // 0.3 s is half a beat at 100 bpm (master) and a beat at 200 bpm (own).
        assert!((heard.beats - 3.5).abs() < 1e-9);
        assert!((heard.of_track(1) - 3.5).abs() < 1e-9);
        assert!((heard.of_track(2) - 5.5).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn the_buffer_length_reaches_the_schedule_of_the_next_frame() {
        let (app, output, _host) = with_sound();
        let mut harness = harness_for(app);
        {
            let mut state = output.borrow_mut();
            state.playing = true;
            state.buffer = Some(Duration::from_millis(5));
        }
        harness.step();
        harness.get_by_label("Stop");
    }

    // ---- identity of tracks --------------------------------------------------

    #[test]
    fn an_open_equalizer_stays_with_its_track_when_a_row_above_is_removed() {
        let mut harness = harness();
        harness.get_by_label("Track 2 equalizer").click();
        harness.run();
        harness.get_by_label("Track 2 equalizer low");

        // The ride goes: the hi-hat is track 1 now, with its equalizer still open.
        harness.get_by_label("Remove track 1").click();
        harness.run();
        harness.run();
        harness.get_by_label("Track 1 equalizer low");
        assert!(harness.query_by_label("Track 2 equalizer low").is_none());
    }

    #[test]
    fn the_arrangement_names_tracks_by_their_row_and_not_their_place() {
        let mut app = quiet();
        let (before, _) = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        let names: Vec<_> = (0..4).map(|track| before.track_id(track)).collect();
        assert_eq!(
            names,
            app.model
                .rows
                .iter()
                .map(|row| TrackId(row.id.get()))
                .collect::<Vec<_>>()
        );
        app.model.remove_row(1);
        let (after, _) = app.resolve_arrangement(EXPORT_SAMPLE_RATE, Which::EveryTrack);
        // The third track is the second now, and still has its name.
        assert_eq!(after.track_id(1), before.track_id(2));
        assert_eq!(after.track_id(2), before.track_id(3));
    }

    #[test]
    fn a_pattern_the_audio_cannot_play_is_reported_not_hidden() -> Result<(), Box<dyn Error>> {
        let model = four_tracks();
        let sound = syzygy_audio::Sound::from(vec![0.0_f32]);
        let (arrangement, problem) = arrange(Layout::of(&model), &model, Vec::new());
        assert_eq!(arrangement.pattern().tracks.len(), 0);
        assert!(problem.is_none());

        let short = Track {
            part: Instrument::Kick.into(),
            cell: "X".parse()?,
            step: syzygy_engine::StepDuration::new(1, 2_000_000)?,
        };
        let mut layout = Layout::of(&model);
        layout.pattern.tracks = vec![short];
        let (arrangement, problem) = arrange(layout, &model, vec![sound.into()]);
        assert_eq!(arrangement, Arrangement::default());
        let expected = Problem {
            file: None,
            text: "the pattern cannot be played: track 0 has a step shorter than 1/1024 of a beat"
                .to_owned(),
        };
        assert_eq!(problem, Some(expected));
        Ok(())
    }

    // ---- what the steps are called ----------------------------------------------

    #[test]
    fn steps_and_cell_buttons_are_named_by_track_number() -> Result<(), Box<dyn Error>> {
        let mut harness = harness();
        harness.run();
        // Two tracks on the same instrument still need distinct control names.
        let model = &mut harness.state_mut().model;
        model.add_row();
        row_mut(model, 4)?.instrument = row(model, 0)?.instrument.clone();
        harness.run();
        let model = &harness.state().model;
        assert_eq!(row(model, 0)?.instrument, row(model, 4)?.instrument);
        harness.get_by_label("Track 1 step 1: accent");
        harness.get_by_label("Track 5 step 1: accent");
        harness.get_by_label("Track 1 shorter cell");
        harness.get_by_label("Track 5 longer cell");
        Ok(())
    }
}
