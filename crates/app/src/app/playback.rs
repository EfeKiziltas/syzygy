//! What the audio thread is given and told: Play and Stop, and the arrangement with its sounds.

use std::time::Instant;

use eframe::egui;
use syzygy_audio::Arrangement;
use syzygy_engine::Step;

use super::DrumApp;
use super::playback_notes::{ClockChange, Heard};
use super::redraw::FRAME_INTERVAL;
use crate::audio_link::{Command, RETRY_INTERVAL, Update, Wanted};
use crate::ui::{SoundTarget, TrackListOutput};
use syzygy::notice::{Notice, Topic};
use syzygy_document::arrangement::{Problem, Snapshot, arrange};
use syzygy_document::exports::EXPORT_SAMPLE_RATE;
use syzygy_document::model::{Model, Position, RowId};
use syzygy_document::save_point::SavePoint;
use syzygy_document::settings::Settings;
use syzygy_document::sound_library::Lost;

/// Whether the sounds last built for playback are the ones the tracks ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sounds {
    /// Every track has the sound it asks for.
    AsChosen,
    /// A synthesised sound stands in for a file that could not be loaded. Holds
    /// what was wrong, to tell whether the next arrangement has the same to say.
    StandIn(Vec<Problem>),
}

impl Sounds {
    /// Has what is wrong told again, even if it is the same: the user just asked
    /// for these sounds.
    fn say_again(&mut self) {
        if let Self::StandIn(problems) = self {
            problems.clear();
        }
    }
}

/// Only a full queue calls for a timed retry. Synthesis wakes the window itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Delivery {
    Complete,
    Preparing,
    QueueFull,
}

/// A fresh press refreshes missing sounds. A retry already asked for
/// them and backs off from the time of this frame if the queue is full.
#[derive(Clone, Copy)]
enum Play {
    Pressed,
    Retry(Instant),
}

impl DrumApp {
    pub(super) fn toggle_play(&mut self) {
        let command = self.audio.transport().map(|state| self.audio.button(state));
        self.press_transport(command);
    }

    /// Where playback is in what is being heard: the position the audio thread
    /// published for the master and for every track, one output latency ago.
    /// `None` without an output that works.
    pub(super) fn heard_position(&self) -> Option<Position> {
        self.audio.heard_position(&self.model)
    }

    /// Stop takes priority over edits and file dialogs. Autoplay can
    /// start outside a frame, when there is no final snapshot to reuse.
    pub(super) fn press_transport(&mut self, command: Option<Command>) {
        match command {
            None => {
                self.notices.remind(Topic::Output);
            }
            Some(Command::Stop) => {
                self.playback.hush();
                self.audio
                    .send_transport(Command::Stop, false, self.host.now());
            }
            Some(Command::Play) => {
                self.send_and_play(&self.wanted(), Play::Pressed);
            }
        }
    }

    /// A pending Stop never waits for the current pattern or a file dialog.
    pub(super) fn retry_stop(&mut self, now: Instant) {
        if self.audio.due(Command::Stop, now) {
            self.audio
                .send_transport(Command::Stop, true, self.host.now());
        }
    }

    /// A minimised window can consume the only wake from synthesis.
    /// Finish a groove here, but let the visible controls settle edits
    /// and file decisions. A menu Stop still takes priority.
    pub(super) fn deliver_hidden(&mut self, ctx: &egui::Context) {
        use crate::menu::MenuAction;
        let now = self.host.now();
        let shown = self.audio.transport().map(|state| self.audio.button(state));
        let mut stop = false;
        for action in self.menu_events.iter().flat_map(|events| events.try_iter()) {
            if action == MenuAction::TogglePlay && shown != Some(Command::Play) {
                stop = shown == Some(Command::Stop);
            } else {
                self.window.deferred.push(action);
            }
        }
        if stop && !self.audio.stopping() {
            self.press_transport(Some(Command::Stop));
        } else {
            self.retry_stop(now);
        }
        let can_deliver = self.window.deferred.is_empty()
            && self.window.phase == super::Phase::Editing
            && syzygy::focus::Press::current(ctx) == syzygy::focus::Press::None;
        if can_deliver {
            let delivery =
                self.deliver_frame(&self.wanted(), false, syzygy::focus::Press::None, now);
            if delivery == Delivery::QueueFull {
                ctx.request_repaint_after(RETRY_INTERVAL);
            }
            if delivery == Delivery::Complete {
                self.send_stroke(false, ctx);
            }
        }
        if (can_deliver || self.audio.stopping())
            && let Some(wait) = self.audio.retry_wait(now)
        {
            ctx.request_repaint_after(wait);
        }
    }

    /// Deliver edits once, whether Play is new, due for retry or still
    /// waiting for a deferred gesture that can cancel it.
    pub(super) fn deliver_frame(
        &mut self,
        wanted: &Wanted,
        play: bool,
        press: syzygy::focus::Press,
        now: Instant,
    ) -> Delivery {
        if self.window.phase == super::Phase::Closing {
            self.playback.hush();
            return Delivery::Complete;
        }
        if self.is_asking()
            || matches!(self.window.phase, super::Phase::AfterExport(_))
            || self
                .window
                .deferred
                .contains(&crate::menu::MenuAction::Quit)
        {
            self.audio.cancel_play();
            self.playback.hush();
            return self.send_wanted(wanted);
        }
        if play {
            self.playback.expect_transport_update(now);
            self.send_and_play(wanted, Play::Pressed)
        } else if !press.holds_play() && self.audio.due(Command::Play, now) {
            self.send_and_play(wanted, Play::Retry(now))
        } else {
            self.send_wanted(wanted)
        }
    }

    /// Give the device the final edits once. A queue refusal holds back
    /// Play and any preview. Other problems keep their own notices.
    fn send_and_play(&mut self, wanted: &Wanted, play: Play) -> Delivery {
        if let Play::Pressed = play {
            self.playback.starts();
            // The file may be back on disk even without an edit.
            if matches!(self.sounds, Sounds::StandIn(_)) {
                self.ask_for_sounds();
            }
        }
        let delivery = self.send_wanted(wanted);
        match delivery {
            Delivery::Preparing => self.audio.wait_for_sounds(),
            Delivery::QueueFull => {
                let next = match play {
                    Play::Pressed => self.host.now(),
                    Play::Retry(now) => now + RETRY_INTERVAL,
                };
                self.audio.hold(Command::Play, next);
            }
            Delivery::Complete => {
                let retry = matches!(play, Play::Retry(_));
                if self
                    .audio
                    .send_transport(Command::Play, retry, self.host.now())
                    && retry
                {
                    // A late first buffer may arrive after the original press stopped waking the window.
                    self.playback.expect_transport_update(self.host.now());
                }
            }
        }
        delivery
    }

    /// Everything that the audio thread is to have now.
    pub(super) fn wanted(&self) -> Wanted {
        Wanted {
            pattern: Snapshot::of(&self.model),
            metronome: self.settings.metronome,
        }
    }

    /// What is `wanted` of the model, with the sound of every track at `sample_rate`,
    /// and what is wrong with it (see [`arrange`]).
    pub(super) fn resolve_arrangement(
        &mut self,
        wanted: &Snapshot,
        sample_rate: u32,
    ) -> (Arrangement, Vec<Problem>) {
        arrange(wanted, &mut self.library, sample_rate)
    }

    /// Has the sounds given to the audio thread again, and what is wrong with them
    /// told again, although the model may not have changed: the user asked for them.
    pub(super) fn ask_for_sounds(&mut self) {
        self.audio.forget_arrangement();
        self.sounds.say_again();
    }

    /// Puts another pattern, opened or restored, in place of the model. There is
    /// no Undo back to the one before.
    pub(super) fn replace_pattern(&mut self, model: Model, save_point: SavePoint) {
        self.pattern_revision = self.pattern_revision.wrapping_add(1);
        self.follow = false;
        self.window.deferred.retain(|action| action.is_global());
        self.save_point = save_point;
        self.history.reset(&model);
        self.model = model;
        self.playback.replaced();
        self.playback.hush();
        // A sound file of this pattern replaced since it was read is read again.
        self.library.retain_used(&self.model.rows);
        self.library.reread_changed(Lost::Drop);
        // The audio thread is given the pattern whole, even one that equals what
        // it has: its sound files may have changed.
        self.audio.forget_pattern();
        self.sounds.say_again();
    }

    /// Like [`resolve_arrangement`](Self::resolve_arrangement), and tells the
    /// user about any sound problem. Several problems are summed up, so that the
    /// notice stays short however many tracks there are.
    ///
    /// An arrangement is built for every edit, and again for an audio thread that
    /// refused it. The same wrong with the same files is no news then: the user
    /// was told, and may have dismissed it. Whoever asks for the sounds, by Play,
    /// by picking a file or by opening a pattern, is told again
    /// ([`ask_for_sounds`](Self::ask_for_sounds),
    /// [`replace_pattern`](Self::replace_pattern)).
    pub(super) fn build_arrangement(&mut self, wanted: &Snapshot, sample_rate: u32) -> Arrangement {
        let (arrangement, problems) = self.resolve_arrangement(wanted, sample_rate);
        self.library.retain_rates(sample_rate, EXPORT_SAMPLE_RATE);
        let warning = match problems.as_slice() {
            [] => None,
            [one] => Some(format!("{}; using a synthesised sound instead", one.text)),
            [first, ..] => Some(format!(
                "{} sound files could not be loaded; using synthesised sounds instead (first: {})",
                problems.len(),
                first.text
            )),
        };
        if let Some(warning) = warning {
            let problems = Sounds::StandIn(problems);
            if self.sounds != problems {
                let now = self.host.now();
                let notice = Notice::warning(warning);
                self.notices.post(Topic::Sounds, notice, now);
            }
            self.sounds = problems;
        } else {
            // The files are back: a warning about them is no longer true.
            self.notices.take(Topic::Sounds);
            self.sounds = Sounds::AsChosen;
        }
        arrangement
    }

    fn arrangement_update(&mut self, pattern: &Snapshot) -> Update {
        let Some(rate) = self.audio.arrangement_needed(pattern) else {
            if self.preparation.take_finished().is_some() {
                // Undo can return to the exact accepted mix after a new
                // WAV was decoded for an edit that never reached the queue.
                self.library.retain_used(&self.model.rows);
            }
            return Update::Unchanged;
        };
        let mut started = false;
        if self.preparation.ready(
            &mut self.library,
            pattern.playback().tracks,
            rate,
            None,
            |work| {
                started = true;
                self.host.synthesise(work)
            },
        ) {
            return Update::Replace(self.build_arrangement(pattern, rate));
        }
        // Each batch may add files and partial results, even if a series
        // of edits never lets us finish a mix. Idle passes add nothing.
        if started {
            self.library
                .retain_playback(&self.model.rows, self.audio.accepted_tracks());
            self.library.retain_rates(rate, EXPORT_SAMPLE_RATE);
        }
        Update::Preparing
    }

    /// Gives the audio thread any pattern, sounds, tempo, volume, equalizer or
    /// metronome it has not seen yet. Recheck the latest tracks before
    /// delivery, even if the worker has just finished a different edit.
    pub(super) fn send_wanted(&mut self, wanted: &Wanted) -> Delivery {
        let update = self.arrangement_update(&wanted.pattern);
        let layout = wanted.pattern.playback().tracks.layout();
        let built = matches!(update, Update::Replace(_));
        let preparing = matches!(update, Update::Preparing);
        let mut change = if built {
            ClockChange::arrangement(
                self.audio
                    .accepted_tracks()
                    .map(syzygy_document::arrangement::Tracks::layout),
                layout,
            )
        } else {
            ClockChange::Same
        };
        let previous = self.audio.accepted_tempo();
        let bar = self.audio.accepted_bar();
        let refused = self.audio.send(wanted, update);
        let accepted = self.audio.has_arrangement(&wanted.pattern);
        if built {
            if accepted {
                self.library.retain_used(&self.model.rows);
            } else {
                self.library
                    .retain_playback(&self.model.rows, self.audio.accepted_tracks());
            }
        }
        let bar_changed = self.audio.accepted_bar() != bar;
        if accepted || bar_changed {
            // The callback can finish a count between the first reading
            // and acceptance. Recheck even if it already reports Playing.
            if self.audio.accepted_tempo() != previous || bar_changed {
                change = ClockChange::Redraw;
            }
            let seen_by = self.host.now() + self.audio.buffer_duration() + FRAME_INTERVAL;
            let transport = self.audio.transport().unwrap_or_default();
            self.playback.accepted(transport, seen_by, change);
        }
        if refused {
            Delivery::QueueFull
        } else if preparing {
            Delivery::Preparing
        } else {
            Delivery::Complete
        }
    }
}

impl DrumApp {
    /// Takes note of what is to be heard after a frame of the track list.
    pub(super) fn hear_tracks(&mut self, tracks: &TrackListOutput) {
        self.hear_change(tracks.changed);
        let Some(track) = tracks.listen.and_then(|id| self.preview_of(id)) else {
            return;
        };
        self.playback.hear(track);
        if self.audio.transport().is_none() {
            // Nothing can be heard. The notice says why, unless it was dismissed.
            self.notices.remind(Topic::Output);
        }
    }

    /// Has the track that was `changed`, if any, heard once.
    pub(super) fn hear_change(&mut self, changed: Option<RowId>) {
        self.hear_if_stopped(changed.and_then(|id| self.preview_of(id)));
    }

    fn preview_of(&self, id: RowId) -> Option<Heard> {
        let row = self.model.rows.iter().find(|row| row.id == id)?;
        Some(Heard::Track(SoundTarget::of(row)))
    }

    /// Has the metronome heard once if it was given another sound since `before`.
    pub(super) fn hear_metronome(&mut self, before: Settings) {
        let is_new = self.settings.metronome.sound != before.metronome.sound;
        self.hear_if_stopped(is_new.then_some(Heard::Click));
    }

    /// Has `what` changed heard once, but only while nothing plays: in a groove or a
    /// count it would come between the beats.
    fn hear_if_stopped(&mut self, what: Option<Heard>) {
        if let Some(what) = what
            && self.audio.can_preview()
        {
            self.playback.hear(what);
        }
    }

    /// Sends the stroke or the click that is to be heard once. `refused` says
    /// that the queue of the audio thread had no room for all the changes before
    /// it.
    ///
    /// While the mouse is down it waits: the press that ended one change may be
    /// the click on "Listen" or Play. With a full queue it is kept for another
    /// frame. It is dropped when there is no output or no such track any more,
    /// so that it never waits for good.
    pub(super) fn send_stroke(&mut self, refused: bool, ctx: &egui::Context) {
        let Some(what) = self.playback.take_heard() else {
            return;
        };
        let refused = refused
            || match &what {
                Heard::Track(target) => target
                    .place_in(&self.model)
                    .filter(|&place| self.model.is_audible(place))
                    .is_some_and(|place| self.audio.strike(place, Step::Accent)),
                Heard::Click => self.audio.click(),
            };
        if refused {
            self.playback.hear(what);
            ctx.request_repaint_after(RETRY_INTERVAL);
        }
    }
}
