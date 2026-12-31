//! What the audio thread is given and told: Play and Stop, and the arrangement with its sounds.

use std::time::Instant;

use eframe::egui;
use syzygy_audio::Arrangement;
use syzygy_engine::Step;

use super::DrumApp;
use super::playback_notes::{ClockChange, Heard};
use super::redraw::FRAME_INTERVAL;
use crate::audio_link::{Command, RETRY_INTERVAL, Wanted};
use crate::ui::{SoundTarget, TrackListOutput};
use syzygy::notice::{Notice, Topic};
use syzygy_document::arrangement::{Problem, Snapshot, arrange};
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

    /// Starts playback, or stops it if it is running. Does nothing without sound.
    ///
    /// Starting is from beat 0, so every track lines up again. A sound file
    /// that could not be loaded is tried again first, so that a file put back
    /// since then is heard, as it would be in an export. Only then: nothing
    /// looks at the disk while all sounds are in order. Play is not sent ahead
    /// of a change the audio thread has no room for yet (see
    /// [`ready_to_play`](Self::ready_to_play)).
    pub(super) fn press_transport(&mut self, command: Option<Command>) {
        let Some(command) = command else {
            // Nothing can play. The notice says why, unless it was dismissed.
            self.notices.remind(Topic::Output);
            return;
        };
        match command {
            Command::Stop => self.playback.hush(),
            Command::Play => {
                self.playback.starts();
                if matches!(self.sounds, Sounds::StandIn(_)) {
                    self.ask_for_sounds();
                }
                if !self.ready_to_play() {
                    self.audio.hold(Command::Play, self.host.now());
                    return;
                }
            }
        }
        self.audio.send_transport(command, false, self.host.now());
    }

    /// Sends `command` again if it is the one the audio thread did not take
    /// and its time has come (see [`AudioLink::due`](crate::audio_link::AudioLink::due)).
    ///
    /// A Stop never waits. It is tried again before anything else in a frame,
    /// ahead of a file dialog that the frame may open. A Play waits until it
    /// is [ready](Self::ready_to_play), so that it never starts with older
    /// settings, and is tried again at the end of the frame, after its edits.
    pub(super) fn retry(&mut self, command: Command, now: Instant) {
        if !self.audio.due(command, now) {
            return;
        }
        if command == Command::Play && !self.ready_to_play() {
            self.audio.hold(command, now + RETRY_INTERVAL);
        } else if self.audio.send_transport(command, true, self.host.now())
            && command == Command::Play
        {
            // The first buffer may arrive after the original press has stopped waking the window.
            self.playback.expect_transport_update(self.host.now());
        }
    }

    /// Everything that the audio thread is to have now.
    pub(super) fn wanted(&self) -> Wanted {
        Wanted {
            pattern: Snapshot::of(&self.model),
            metronome: self.settings.metronome,
        }
    }

    /// Whether Play can be sent now. Pending changes are sent first, and Play
    /// has to wait only if the audio thread's queue refused one of them, or
    /// the first beats would be played without it. Another kind of problem
    /// does not hold Play back.
    fn ready_to_play(&mut self) -> bool {
        let wanted = self.wanted();
        !self.audio.pending(&wanted) || !self.send_wanted(&wanted)
    }

    /// What is `wanted` of the model, with the sound of every track at `sample_rate`,
    /// and what is wrong with it (see [`arrange`]).
    pub(super) fn resolve_arrangement(
        &mut self,
        wanted: &Snapshot,
        sample_rate: u32,
    ) -> (Arrangement, Vec<Problem>) {
        let arranged = arrange(wanted, &mut self.library, sample_rate);
        // Sounds of tracks that were removed or changed are no longer needed.
        self.library.retain_used(&self.model.rows);
        arranged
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
        self.save_point = save_point;
        self.history.reset(&model);
        self.model = model;
        self.playback.replaced();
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

    /// Gives the audio thread any pattern, sounds, tempo, volume, equalizer or
    /// metronome it has not seen yet (see [`AudioLink::send`](crate::audio_link::AudioLink::send)). Returns whether the
    /// queue refused something.
    pub(super) fn send_wanted(&mut self, wanted: &Wanted) -> bool {
        // In two steps: building the arrangement needs `self` as a whole.
        let arrangement = self
            .audio
            .arrangement_needed(&wanted.pattern)
            .map(|sample_rate| self.build_arrangement(&wanted.pattern, sample_rate));
        let layout = &wanted.pattern.tracks.layout;
        let mut change = if arrangement.is_some() {
            ClockChange::arrangement(self.audio.accepted_layout(), layout)
        } else {
            ClockChange::Same
        };
        let previous = self.audio.accepted_tempo();
        let metronome = self.audio.metronome_accepted();
        let refused = self.audio.send(wanted, arrangement);
        if self.audio.has_arrangement(&wanted.pattern) {
            // A tempo can be accepted in a later frame than its arrangement.
            // Replacing a pattern forgets the old tempo even while the count runs.
            if self.audio.accepted_tempo() != previous {
                change = if layout.has_own_tempo() || change == ClockChange::Shift {
                    ClockChange::Shift
                } else {
                    ClockChange::Redraw
                };
            }
            let seen_by = self.host.now() + self.audio.buffer_duration() + FRAME_INTERVAL;
            // The count can finish before the next draw at the old tempo.
            let transport = self.audio.transport().unwrap_or_default();
            if transport == syzygy_audio::Transport::CountingIn
                && metronome
                && !self.audio.metronome_accepted()
            {
                change = ClockChange::Redraw;
            }
            self.playback.accepted(transport, seen_by, change);
        }
        refused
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
        if ctx.input(|input| input.pointer.any_down()) {
            return;
        }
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
