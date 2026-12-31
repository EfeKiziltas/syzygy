//! What the window remembers of the playback from one frame to the next.
//!
//! The audio thread answers a little later than it is told, so some of what
//! happens in a frame matters in a later one. Each method is something that
//! happens; what it means for the notes is decided here and nowhere else. Whether a
//! track may be heard now is for `playback.rs`: it takes the audio and the mouse to say.

use std::time::{Duration, Instant};

use crate::ui::SoundTarget;
use syzygy_audio::Transport;
use syzygy_document::arrangement::Layout;

/// After Play or Stop is pressed, the window keeps looking for this long for the audio
/// thread's answer, because it only picks the command up at its next buffer.
const SETTLE_TIME: Duration = Duration::from_millis(250);

/// Whether the tracks line up as they would have from beat 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Alignment {
    /// Playing from beat 0 (or stopped): the pattern realigns at its cycle.
    #[default]
    FromStart,
    /// A tempo changed while playing, so a track with its own tempo no longer
    /// sits where it would have from beat 0. The next Play starts over.
    LostUntilPlay,
}

/// Effect of one accepted batch on the next playhead reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClockChange {
    Same,
    Redraw,
    Shift,
}

impl ClockChange {
    pub(super) fn arrangement(before: Option<&Layout>, now: &Layout) -> Self {
        let Some(before) = before else {
            return if now.has_own_tempo() {
                Self::Shift
            } else {
                Self::Redraw
            };
        };
        // The same length in master beats can mean different local grids.
        if before.changes_track_tempo(now) {
            Self::Shift
        } else if now.converted_for != before.converted_for
            || now.ids != before.ids
            || now
                .pattern
                .tracks
                .iter()
                .zip(&before.pattern.tracks)
                .any(|(new, old)| new.step.beats() != old.step.beats())
        {
            Self::Redraw
        } else {
            Self::Same
        }
    }
}

/// What can be heard once, playing or not.
#[derive(Debug, PartialEq)]
pub(super) enum Heard {
    /// A stroke of this track.
    Track(SoundTarget),
    /// A click of the metronome.
    Click,
}

/// What is remembered of the playback.
#[derive(Debug, Default)]
pub(super) struct PlaybackNotes {
    /// Whether the tracks with their own tempo still line up as from beat 0.
    alignment: Alignment,
    /// When to read the first positions with the newly accepted clocks.
    look_again: Option<Instant>,
    /// Until when the window keeps redrawing to see Play or Stop take effect.
    settle_until: Option<Instant>,
    /// What is to be heard once, when the audio thread has all that it is to have.
    hear_next: Option<Heard>,
}

impl PlaybackNotes {
    /// Keep drawing briefly while the output publishes its new transport.
    pub(super) fn expect_transport_update(&mut self, now: Instant) {
        self.settle_until = Some(now + SETTLE_TIME);
    }

    /// The groove is to start from beat 0, which lines every track up.
    pub(super) fn starts(&mut self) {
        self.alignment = Alignment::FromStart;
        // The groove itself is heard, and its first beat needs no second stroke.
        self.hear_next = None;
    }

    /// Another pattern is in place of the one there was. What happened to the
    /// tempo of that one says nothing about this one. If it is playing,
    /// [`accepted`](Self::accepted) tells whether it lines up.
    ///
    /// The rest is about the audio thread, or about a track that is then gone.
    pub(super) fn replaced(&mut self) {
        let Self {
            alignment,
            look_again: _,
            settle_until: _,
            hear_next: _,
        } = self;
        *alignment = Alignment::FromStart;
    }

    /// The arrangement and master rate can arrive in separate buffers.
    /// Alignment depends on what reached playback after the count.
    pub(super) fn accepted(&mut self, transport: Transport, seen_by: Instant, change: ClockChange) {
        if change == ClockChange::Shift && transport == Transport::Playing {
            self.alignment = Alignment::LostUntilPlay;
        }
        if transport != Transport::Stopped && change != ClockChange::Same {
            self.look_again = Some(seen_by);
        }
    }

    /// Forgets what is over by `now`.
    pub(super) fn expire(&mut self, now: Instant) {
        self.settle_until = self.settle_until.filter(|until| now < *until);
        self.look_again = self.look_again.filter(|at| now < *at);
    }

    /// Whether a recent command is still in its fast redraw period.
    pub(super) fn is_settling(&self) -> bool {
        self.settle_until.is_some()
    }

    /// How long from `now` until the window has to be drawn once more to show
    /// the newly published clocks, if needed.
    pub(super) fn look_again(&self, now: Instant) -> Option<Duration> {
        let at = self.look_again?;
        Some(at.saturating_duration_since(now))
    }

    /// Whether the tracks line up only after the next Play.
    pub(super) fn has_lost_alignment(&self) -> bool {
        self.alignment == Alignment::LostUntilPlay
    }

    /// `what` is to be heard once, in place of what still waits for it.
    pub(super) fn hear(&mut self, what: Heard) {
        self.hear_next = Some(what);
    }

    /// Nothing is to be heard any more.
    pub(super) fn hush(&mut self) {
        self.hear_next = None;
    }

    /// What is to be heard once, which is said once.
    pub(super) fn take_heard(&mut self) -> Option<Heard> {
        self.hear_next.take()
    }
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;
    use syzygy_document::fixtures::four_tracks;
    use syzygy_document::model::Model;
    use syzygy_engine::Tempo;

    type TestResult = Result<(), Box<dyn Error>>;

    /// Four tracks, the first with a tempo of its own.
    fn own_tempo(bpm: u16) -> Result<Model, Box<dyn Error>> {
        let mut model = four_tracks();
        model.set_own_bpm(0, Some(Tempo::new(bpm)?));
        Ok(model)
    }

    /// The notes after the tempo of a track changed while playing.
    fn out_of_line() -> Result<PlaybackNotes, Box<dyn Error>> {
        let mut model = own_tempo(80)?;
        let before = Layout::of(&model);
        model.set_own_bpm(0, Some(Tempo::new(90)?));
        let mut notes = PlaybackNotes::default();
        let change = ClockChange::arrangement(Some(&before), &Layout::of(&model));
        notes.accepted(Transport::Playing, Instant::now(), change);
        assert!(notes.has_lost_alignment());
        Ok(notes)
    }

    #[test]
    fn play_and_another_pattern_line_the_tracks_up() -> TestResult {
        for lines_up in [PlaybackNotes::starts, PlaybackNotes::replaced] {
            let mut notes = out_of_line()?;
            lines_up(&mut notes);
            assert!(!notes.has_lost_alignment());
        }
        Ok(())
    }

    #[test]
    fn stop_does_not_line_the_tracks_up() -> TestResult {
        let mut notes = out_of_line()?;
        notes.expect_transport_update(Instant::now());
        assert!(notes.has_lost_alignment());
        Ok(())
    }

    #[test]
    fn equal_converted_steps_can_hide_a_faster_local_grid() -> TestResult {
        use syzygy_document::model::StepChoice;
        let mut model = own_tempo(120)?;
        model.rows.truncate(1);
        model.bpm = Tempo::new(60)?;
        model.rows.first_mut().ok_or("row")?.step = StepChoice::Quarter;
        let before = Layout::of(&model);
        model.bpm = Tempo::new(240)?;
        model.rows.first_mut().ok_or("row")?.step = StepChoice::Sixteenth;
        let after = Layout::of(&model);
        let step = |layout: &Layout| layout.pattern.tracks.first().map(|t| t.step.beats());
        assert_eq!(step(&before), step(&after));
        // Only the arrangement arrived. The master rate is still 60.
        assert_eq!(
            ClockChange::arrangement(Some(&before), &after),
            ClockChange::Redraw
        );
        Ok(())
    }

    #[test]
    fn a_new_clock_accepted_while_playing_is_looked_at_again_once() -> TestResult {
        let now = Instant::now();
        let later = now + Duration::from_millis(60);
        let mut model = four_tracks();
        let before = Layout::of(&model);
        model.cycle_step(0, 0);
        let edited = Layout::of(&model);
        let mut own = model.clone();
        own.set_own_bpm(0, Some(own.bpm));
        let own = Layout::of(&own);
        let mut shorter = model.clone();
        shorter.rows.first_mut().ok_or("track")?.step = syzygy_document::model::StepChoice::Eighth;
        let shorter = Layout::of(&shorter);
        model.move_row(0, 1);
        let moved = Layout::of(&model);
        for (after, playing, looks) in [
            (&edited, true, false),
            (&own, true, true),
            (&shorter, true, true),
            (&moved, false, false),
            (&moved, true, true),
        ] {
            let mut notes = PlaybackNotes::default();
            let change = ClockChange::arrangement(Some(&before), after);
            assert_eq!(notes.look_again(now), None);
            notes.accepted(
                if playing {
                    Transport::Playing
                } else {
                    Transport::Stopped
                },
                later,
                change,
            );
            let wait = looks.then_some(Duration::from_millis(60));
            assert_eq!(notes.look_again(now), wait);
            // The same arrangement is there in every later frame.
            notes.expire(later);
            notes.accepted(Transport::Playing, later, ClockChange::Same);
            assert_eq!(notes.look_again(now), None);
        }
        Ok(())
    }

    #[test]
    fn a_track_is_heard_once_and_not_when_the_groove_starts() -> TestResult {
        let model = four_tracks();
        let first = model.rows.first().ok_or("no track")?;
        let second = model.rows.last().ok_or("no track")?;
        let mut notes = PlaybackNotes::default();
        notes.hear(Heard::Track(SoundTarget::of(first)));
        notes.hear(Heard::Track(SoundTarget::of(second)));
        assert_eq!(
            notes.take_heard(),
            Some(Heard::Track(SoundTarget::of(second)))
        );
        assert_eq!(notes.take_heard(), None);
        for silences in [PlaybackNotes::starts, PlaybackNotes::hush] {
            notes.hear(Heard::Track(SoundTarget::of(first)));
            silences(&mut notes);
            assert_eq!(notes.take_heard(), None);
        }
        Ok(())
    }
}
