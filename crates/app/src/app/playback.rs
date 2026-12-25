//! What the audio thread is given and told: Play and Stop, and the arrangement with its sounds.

use std::path::PathBuf;
use std::time::Instant;

use eframe::egui;
use syzygy_audio::{Arrangement, ArrangementError, Sound, SoundSet};
use syzygy_engine::Step;

use super::redraw::FRAME_INTERVAL;
use super::{Alignment, DrumApp};
use crate::audio_link::{Command, Layout, RETRY_INTERVAL, Snapshot};
use crate::document::SavePoint;
use crate::ui::TrackListOutput;
use syzygy::instrument::Voice;
use syzygy::model::{Model, Position, RowId};
use syzygy::notice::{Notice, Topic};
use syzygy::sound_library::Lost;

/// Whether a change of the order of the tracks is still on its way to the audio thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderChange {
    /// Nothing is waiting for the audio thread.
    Settled,
    /// The order of the tracks changed while playing, and the audio thread has
    /// not accepted the arrangement with it yet.
    Unsent,
}

/// Why an arrangement does not sound as the pattern asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Problem {
    /// The sound file that could not be loaded; `None` when the pattern
    /// itself could not be played. Two files of the same name read the same
    /// in `text`, and this tells them apart.
    pub(super) file: Option<PathBuf>,
    /// What is wrong, as part of a sentence.
    pub(super) text: String,
}

/// Whether the sounds last built for playback are the ones the tracks ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sounds {
    /// Every track has the sound it asks for.
    AsChosen,
    /// A default sound stands in for a file that could not be loaded. Holds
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

/// Which tracks need the sound they ask for when an arrangement is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    /// Every track, as playback does: a mute can be taken off at any moment.
    EveryTrack,
    /// Only the tracks that are heard, as a WAV export does.
    HeardTracks,
}

impl DrumApp {
    /// Where playback is in what is being heard: the position the audio thread
    /// published for the master and for every track, one output latency ago.
    /// `None` without an output that works.
    pub(super) fn heard_position(&self) -> Option<Position> {
        let rendered = self.audio.rendered_position()?;
        Some(self.audio.latency().map_or(rendered, |latency| {
            rendered.delayed(latency, self.model.bpm, &self.model.rows)
        }))
    }

    /// Starts playback, or stops it if it is running. Does nothing without sound.
    ///
    /// Starting is from beat 0, so every track lines up again. A sound file
    /// that could not be loaded is tried again first, so that a file put back
    /// since then is heard, as it would be in an export. Only then: nothing
    /// looks at the disk while all sounds are in order. Play is not sent ahead
    /// of a change the audio thread has no room for yet (see
    /// [`ready_to_play`](Self::ready_to_play)).
    pub(super) fn toggle_play(&mut self) {
        let Some(playing) = self.audio.playing() else {
            // Nothing can play. The notice says why, unless it was dismissed.
            self.notices.remind(Topic::Output);
            return;
        };
        let command = if playing {
            Command::Stop
        } else {
            self.alignment = Alignment::FromStart;
            // The groove itself is heard, and its first beat needs no second stroke.
            self.hear_next = None;
            if matches!(self.sounds, Sounds::StandIn(_)) {
                self.ask_for_sounds();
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
    /// A sound file that cannot be loaded is replaced by the synthesised sound
    /// of the row (see [`TrackRow::stand_in`](syzygy::model::TrackRow::stand_in)),
    /// so playback always works. Each such problem is also returned as a sentence.
    ///
    /// With [`Which::HeardTracks`], a track that is not heard gets an empty
    /// sound: nothing is read or made for it, and it does not count for how long
    /// a WAV export lets the last sounds ring out. It stays in the arrangement,
    /// so the length of the pattern does not change.
    pub(super) fn resolve_arrangement(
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
                    return SoundSet::from(Sound::from([]));
                }
                // A file is for what one hears now, even if the sound that
                // was read from it before is still playing.
                let failure = (which == Which::HeardTracks)
                    .then(|| self.library.failure_of(row, sample_rate))
                    .flatten()
                    .map(str::to_owned);
                failure
                    .map_or_else(|| self.library.sound_for(row, sample_rate), Err)
                    .unwrap_or_else(|text| {
                        // Only a sound from a file can fail.
                        if let Voice::File(path) = row.voice()
                            && problems
                                .iter()
                                .all(|known| known.file.as_ref() != Some(&path))
                        {
                            let file = Some(path);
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

    /// Has the sounds given to the audio thread again, and what is wrong with them
    /// told again, although the model may not have changed: the user asked for them.
    pub(super) fn ask_for_sounds(&mut self) {
        self.audio.forget_arrangement();
        self.sounds.say_again();
    }

    /// Puts another pattern, opened or restored, in place of the model. There is
    /// no Undo back to the one before.
    pub(super) fn replace_pattern(&mut self, model: Model, save_point: SavePoint) {
        self.save_point = save_point;
        self.history.reset(&model);
        self.model = model;
        // What happened to the tempo of the pattern before says nothing about this
        // one. If it is playing, `note_changes` looks at that when the frame ends.
        self.alignment = Alignment::FromStart;
        // A sound file of this pattern replaced since it was read is read again.
        self.library.retain_used(&self.model.rows);
        self.library.reread_changed(Lost::Drop);
        // The audio thread is given the pattern whole, even one that equals what
        // it has: its sound files may have changed.
        self.audio.forget_everything();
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
    pub(super) fn build_arrangement(&mut self, sample_rate: u32) -> Arrangement {
        let (arrangement, problems) = self.resolve_arrangement(sample_rate, Which::EveryTrack);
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

    /// Gives the audio thread any pattern, sounds, tempo, volume or equalizer
    /// it has not seen yet (see [`AudioLink::send`](crate::audio_link::AudioLink::send)). Returns whether the
    /// queue refused something.
    pub(super) fn send_changes(&mut self) -> bool {
        let wanted = Snapshot::of(&self.model);
        // In two steps: building the arrangement needs `self` as a whole.
        let arrangement = self
            .audio
            .arrangement_needed(&wanted)
            .map(|sample_rate| self.build_arrangement(sample_rate));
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

impl DrumApp {
    /// Takes note of what is to be heard after a frame of the track list.
    pub(super) fn hear_tracks(&mut self, tracks: &TrackListOutput) {
        self.hear_change(tracks.changed);
        self.hear_next = tracks.listen.or(self.hear_next);
        if tracks.listen.is_some() && self.audio.playing().is_none() {
            // Nothing can be heard. The notice says why, unless it was dismissed.
            self.notices.remind(Topic::Output);
        }
    }

    /// Has the track that was `changed`, if any, heard once, unless the groove
    /// plays: then it is heard anyway.
    pub(super) fn hear_change(&mut self, changed: Option<RowId>) {
        if self.audio.playing() != Some(true) {
            self.hear_next = changed.or(self.hear_next);
        }
    }

    /// Sends the stroke of the track that is to be heard once. `refused` says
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
        let Some(id) = self.hear_next.take() else {
            return;
        };
        let Some(place) = self.model.rows.iter().position(|row| row.id == id) else {
            return;
        };
        if refused || self.audio.strike(place, Step::Accent) {
            self.hear_next = Some(id);
            ctx.request_repaint_after(RETRY_INTERVAL);
        }
    }
}

/// Pairs the tracks with their sounds and with what the model says about each
/// row: its strip, its name and its own tempo.
///
/// The model cannot make a step the audio refuses, so this does not fail
/// there; if it ever did, the problem is returned as a sentence next to a
/// silent arrangement, for a notice, instead of being hidden.
pub(super) fn arrange(
    layout: Layout,
    model: &Model,
    sounds: Vec<SoundSet>,
) -> (Arrangement, Option<Problem>) {
    let tracks: Vec<_> = layout.pattern.tracks.into_iter().zip(sounds).collect();
    let built = Arrangement::from_tracks(tracks).map(|arrangement| {
        let arrangement = arrangement
            .with_strips(model.strips())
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

/// The sentence for a pattern the audio cannot play.
fn describe(error: &ArrangementError) -> String {
    format!("the pattern cannot be played: {error}")
}
