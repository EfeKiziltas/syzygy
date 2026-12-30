//! Where playback is, and when that next shows.

use std::time::Duration;

use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{StepDuration, Tempo};

use super::TrackRow;

/// A step duration in beats as a float, for display only.
#[must_use]
pub fn step_beats(step: StepDuration) -> f64 {
    boundary(1.0, step)
}

fn boundary(index: f64, step: StepDuration) -> f64 {
    let beats = step.beats();
    // Step durations stay small, so these conversions never saturate in practice.
    let numer = u32::try_from(*beats.numer()).unwrap_or(u32::MAX);
    let denom = u32::try_from(*beats.denom()).unwrap_or(1).max(1);
    index * f64::from(numer) / f64::from(denom)
}

/// Index and end beat of the step containing the displayed position.
/// Compare against the nearest boundary, rounding only after multiplying
/// the numerator. Dividing 2.4 by a rounded 4/5 would still show step 3
/// just as step 4 starts, then wake the window again straight away.
fn step_at(position: f64, step: StepDuration) -> (f64, f64) {
    if step.period() > 1 {
        // A swung boundary can be a whole step late. The most recent
        // straight boundary has either sounded or is still to come.
        let index = (position / step_beats(step)).floor();
        let at = swung_boundary(index, step);
        return if position < at {
            (index - 1.0, at)
        } else {
            (index, swung_boundary(index + 1.0, step))
        };
    }
    let nearest = (position / step_beats(step)).round();
    let at = boundary(nearest, step);
    if position < at {
        (nearest - 1.0, at)
    } else {
        (nearest, boundary(nearest + 1.0, step))
    }
}

// The index is already floored. Only the displayed position is approximate.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn swung_boundary(index: f64, step: StepDuration) -> f64 {
    step.time_of(index as u64).map_or(f64::INFINITY, |time| {
        *time.numer() as f64 / *time.denom() as f64
    })
}

/// The local grid and clock rate in the same buffer as the position.
/// Both are needed to draw and to predict when the drawing will change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackTiming {
    /// Effective spacing, including the swing heard after the output delay.
    pub step: StepDuration,
    /// Beats per minute of the track's clock.
    pub tempo: Tempo,
}

/// Where playback is: the master position and the position of every track on its own clock.
///
/// A track that follows the master tempo is at the master position. A track
/// with its own tempo is at its own position, in its own beats, which the audio
/// side keeps across every change of any tempo. The window reads them as the
/// audio thread publishes them, so a playhead is always where the sound is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Master beats since beat 0 of the pattern, and before 0 while the metronome counts in.
    pub beats: f64,
    /// The same for each track, counted at its own tempo, by track number.
    pub tracks: [f64; MAX_TRACKS],
    /// Published master rate. A synthetic position can use the model instead.
    pub master: Option<Tempo>,
    /// How long until the next grid already in the output is heard.
    pub grid_change: Option<Duration>,
    /// The output was publishing and the last complete reading was reused.
    pub cached: bool,
    /// Clocks matched by track identity, absent for a row not yet published.
    pub timing: [Option<TrackTiming>; MAX_TRACKS],
    /// The master beat at which Play began: 0, or before that by the count-in of the
    /// metronome. Until beat 0 the metronome counts and no track plays.
    pub start: f64,
}

impl Position {
    /// The position when every track is at `beats`.
    #[must_use]
    pub const fn steady(beats: f64) -> Self {
        Self {
            beats,
            tracks: [beats; MAX_TRACKS],
            master: None,
            grid_change: None,
            cached: false,
            timing: [None; MAX_TRACKS],
            start: 0.0,
        }
    }

    /// The position of one track; the master position if there is no such track.
    #[must_use]
    pub fn of_track(&self, track: usize) -> f64 {
        self.tracks.get(track).copied().unwrap_or(self.beats)
    }

    /// The position that is being heard when the audio thread has rendered
    /// `self` and the sound takes `latency` to reach the listener.
    ///
    /// Every clock goes back by the same time, which is more or fewer beats
    /// depending on its tempo: `master` for the master clock and the tracks
    /// that follow it, the own tempo for the others. None goes below the start:
    /// before the first sound is heard, nothing moved.
    #[must_use]
    pub fn delayed(self, latency: Duration, master: Tempo, rows: &[TrackRow]) -> Self {
        self.delayed_by(latency, master, |index| {
            rows.get(index).and_then(|row| row.own_bpm)
        })
    }

    /// Rewind with the clock rates the output has taken, including while
    /// the editor is waiting for it to take a tempo change.
    #[must_use]
    pub fn delayed_by(
        self,
        latency: Duration,
        master: Tempo,
        tempo: impl Fn(usize) -> Option<Tempo>,
    ) -> Self {
        const UNITS: f64 = 60_000_000_000.0;
        if latency.is_zero() {
            return self;
        }
        let delay = latency.as_secs_f64();
        let earlier = |beats: f64, tempo: Tempo| {
            let offset = delay * f64::from(tempo.bpm()) / 60.0;
            let heard = beats - offset;
            // A nanosecond of delay at one BPM is 1/60 billion of a beat.
            // Recover an integral number of these units only within the
            // rounding error of the rewind. Leave other fractions alone.
            let rounded = (heard * UNITS).round() / UNITS;
            let error = 2.0 * f64::EPSILON * (beats.abs() + offset);
            if (heard - rounded).abs() <= error {
                rounded.max(self.start)
            } else {
                heard.max(self.start)
            }
        };
        let mut tracks = self.tracks;
        for (index, beats) in tracks.iter_mut().enumerate() {
            *beats = earlier(*beats, tempo(index).unwrap_or(master));
        }
        Self {
            beats: earlier(self.beats, master),
            tracks,
            ..self
        }
    }

    /// Whether the metronome counts and the tracks have not started.
    #[must_use]
    pub fn is_counting_in(&self) -> bool {
        self.beats < 0.0
    }

    fn step_at_track(&self, index: usize, row: &TrackRow) -> (f64, f64) {
        let step = self
            .timing
            .get(index)
            .copied()
            .flatten()
            .map_or_else(|| row.step.duration(), |clock| clock.step);
        step_at(self.of_track(index), step)
    }

    /// The index of the step that is sounding when the row's clock is here.
    ///
    /// This is for the playhead on screen, so floats are fine. Anything that is
    /// not a sensible position (NaN, negative, infinite) gives step 0.
    #[must_use]
    pub fn playhead_step(&self, index: usize, row: &TrackRow) -> usize {
        let length = row.cell.len().get();
        let (steps, _) = self.step_at_track(index, row);
        if !steps.is_finite() || steps < 0.0 {
            return 0;
        }
        let length_f64 = f64::from(u32::try_from(length).unwrap_or(u32::MAX));
        float_to_index(steps.rem_euclid(length_f64), length)
    }
}

/// How long until the playhead or the beat readout shows something new, in seconds.
///
/// The window only needs to be drawn again when this much time has passed, so
/// the app asks for a repaint then instead of drawing as fast as it can. For
/// display only, so floats are fine. Returns `None` when the position is not a
/// sensible number or there is no track and no readout to wait for.
#[must_use]
pub fn seconds_until_visible_change(
    position: &Position,
    rows: &[TrackRow],
    master: Tempo,
) -> Option<f64> {
    if !position.beats.is_finite() {
        return None;
    }
    let master = position.master.unwrap_or(master);
    let seconds_per_beat = |tempo: Tempo| 60.0 / f64::from(tempo.bpm());
    // The playhead of a row, which has none before beat 0, moves at each step
    // boundary on its own clock; the beat readout, which shows whole beats, at every whole
    // beat of the master.
    let readout = Some((position.beats.floor() + 1.0 - position.beats) * seconds_per_beat(master));
    let playheads = rows.iter().enumerate().filter_map(|(index, row)| {
        let beats = position.of_track(index);
        let tempo = position
            .timing
            .get(index)
            .copied()
            .flatten()
            .map_or_else(|| row.own_bpm.unwrap_or(master), |clock| clock.tempo);
        (beats.is_finite() && beats >= 0.0).then(|| {
            let (_, next) = position.step_at_track(index, row);
            (next - beats) * seconds_per_beat(tempo)
        })
    });
    playheads
        .chain(readout)
        .chain(position.grid_change.map(|delay| delay.as_secs_f64()))
        .filter(|left| left.is_finite() && *left > 0.0)
        .min_by(f64::total_cmp)
}

// The value is already floored, non-negative and below `length`, so neither
// the truncation nor the sign change can lose anything.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn float_to_index(value: f64, length: usize) -> usize {
    (value as usize).min(length.saturating_sub(1))
}
