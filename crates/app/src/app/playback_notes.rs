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
use syzygy_document::model::Position;

/// After Play or Stop is pressed, the window keeps looking for this long for the audio
/// thread's answer, because it only picks the command up at its next buffer.
const SETTLE_TIME: Duration = Duration::from_millis(250);

/// Effect of one accepted batch on the next playhead reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClockChange {
    Same,
    Redraw,
}

impl ClockChange {
    pub(super) fn arrangement(before: Option<&Layout>, now: &Layout) -> Self {
        let Some(before) = before else {
            return Self::Redraw;
        };
        // The same length in master beats can mean different local grids.
        if before.changes_track_tempo(now)
            || now.converted_for != before.converted_for
            || now.ids != before.ids
            || now
                .pattern
                .tracks
                .iter()
                .zip(&before.pattern.tracks)
                .zip(&now.own_tempos)
                .any(|((new, old), own)| {
                    // A different repeat can turn a whole-cycle offset
                    // into a partial one on an independent clock.
                    new.step.beats() != old.step.beats()
                        || new.cell.len() != old.cell.len()
                        || (own.is_some() && new.step.period() != old.step.period())
                })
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
    /// The most recent audible alignment, retained while stopped.
    shifted: bool,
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
        self.shifted = false;
        // The groove itself is heard, and its first beat needs no second stroke.
        self.hear_next = None;
    }

    /// The clocks of the previous pattern say nothing about this one.
    pub(super) fn replaced(&mut self) {
        self.shifted = false;
    }

    /// An edit can reach the queue during the count but take effect after
    /// the downbeat. Only the next fresh reading tells us where it landed.
    pub(super) fn observed(&mut self, position: &Position) {
        if !position.cached {
            self.shifted = position.shifted;
        }
    }

    /// Acceptance calls for another reading even before a clock changes.
    pub(super) fn accepted(&mut self, transport: Transport, seen_by: Instant, change: ClockChange) {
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
        self.shifted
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

    #[test]
    fn only_a_fresh_reading_can_change_the_alignment_after_play_or_replacement() {
        let mut notes = PlaybackNotes::default();
        let mut position = Position::steady(1.0);
        position.shifted = true;
        for reset in [PlaybackNotes::starts, PlaybackNotes::replaced] {
            notes.observed(&position);
            notes.expect_transport_update(Instant::now());
            assert!(notes.has_lost_alignment());
            reset(&mut notes);
            notes.observed(&Position {
                cached: true,
                ..position
            });
            assert!(!notes.has_lost_alignment());
        }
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
    fn length_changes_on_either_clock_and_independent_swing_need_another_reading() -> TestResult {
        use syzygy_document::model::StepChoice;
        use syzygy_engine::{Swing, SwingAmount};
        let mut model = own_tempo(120)?;
        model.rows.first_mut().ok_or("row")?.step = StepChoice::Eighth;
        model.set_length(0, 1);
        let before = Layout::of(&model);
        let change = |model: &Model| ClockChange::arrangement(Some(&before), &Layout::of(model));
        let length = model.rows.get(1).ok_or("second row")?.cell.len().get();
        model.set_length(1, length + 1);
        assert_eq!(change(&model), ClockChange::Redraw);
        model.set_length(1, length);
        model.cycle_step(0, 0);
        assert_eq!(change(&model), ClockChange::Same);
        model.set_length(0, 2);
        assert_eq!(change(&model), ClockChange::Redraw);
        model.set_length(0, 1);
        model.swing = Swing::Eighth(SwingAmount::DEFAULT);
        assert_eq!(change(&model), ClockChange::Redraw);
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
