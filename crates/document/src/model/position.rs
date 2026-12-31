//! Where playback is, and when that next shows.

use std::num::NonZeroUsize;
use std::time::Duration;

use syzygy_audio::MAX_TRACKS;
use syzygy_engine::{BeatsPerBar, StepDuration, StepPosition, Tempo};

use super::TrackRow;

/// A step duration in beats as a float, for display only.
#[must_use]
pub fn step_beats(step: StepDuration) -> f64 {
    step.nominal_beats_f64()
}

/// Local timing from the same buffer as the position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackTiming {
    /// Number of steps in the cell being heard, even while the editor resizes it.
    pub cell_len: NonZeroUsize,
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
    /// The bar of the audible count-in click, when published.
    pub count_bar: Option<BeatsPerBar>,
    /// Master beats since beat 0 of the pattern, and before 0 while the metronome counts in.
    pub beats: f64,
    /// The same for each track, counted at its own tempo, by track number.
    pub tracks: [f64; MAX_TRACKS],
    /// Published master rate. A synthetic position can use the model instead.
    pub master: Option<Tempo>,
    /// How long until the next change of grid, rate, cell length or phase is heard.
    pub grid_change: Option<Duration>,
    /// A matched track no longer lines up as it would from beat zero.
    pub shifted: bool,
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
            count_bar: None,
            master: None,
            grid_change: None,
            shifted: false,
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
    /// depending on its tempo. Use the published timing when present,
    /// otherwise the row's own tempo or `master`. None goes below the start:
    /// before the first sound is heard, nothing moved.
    #[must_use]
    pub fn delayed(self, latency: Duration, master: Tempo, rows: &[TrackRow]) -> Self {
        self.rewind(latency, master, |index| {
            let row = rows.get(index);
            (row.and_then(|r| r.own_bpm), row.map(|r| r.step.duration()))
        })
    }

    /// Rewind with the clock rates the output has taken, including while
    /// the editor is waiting for it to take a tempo change. The supplied
    /// function provides rates for tracks without a published clock.
    #[must_use]
    pub fn delayed_by(
        self,
        latency: Duration,
        master: Tempo,
        tempo: impl Fn(usize) -> Option<Tempo>,
    ) -> Self {
        self.rewind(latency, master, |index| (tempo(index), None))
    }

    fn rewind(
        self,
        latency: Duration,
        master: Tempo,
        row: impl Fn(usize) -> (Option<Tempo>, Option<StepDuration>),
    ) -> Self {
        if latency.is_zero() {
            return self;
        }
        let master = self.master.unwrap_or(master);
        let delay = latency.as_secs_f64();
        let earlier = |beats: f64, tempo: Tempo, step: Option<StepDuration>| {
            let offset = delay * f64::from(tempo.bpm()) / 60.0;
            let heard = beats - offset;
            // Only compensate for subtraction error at a real boundary.
            // A tuplet can fall between any two whole nanoseconds.
            let error = 2.0 * f64::EPSILON * (beats.abs() + offset);
            let edge = match step {
                // Before beat zero only the whole beats of the count matter.
                _ if heard < 0.0 => heard.ceil(),
                Some(grid) => grid.position_at(heard).map_or(heard, |at| at.next_boundary),
                None => {
                    // A synthetic clock may be delayed before its grid is
                    // attached. Recover a whole nanosecond at one BPM only
                    // in the forward direction, never before a sounding step.
                    const UNITS: f64 = 60_000_000_000.0;
                    (heard * UNITS).round() / UNITS
                }
            };
            if edge > heard && edge - heard <= error {
                edge.max(self.start)
            } else {
                heard.max(self.start)
            }
        };
        let mut tracks = self.tracks;
        for (index, (beats, timing)) in tracks.iter_mut().zip(self.timing).enumerate() {
            let (tempo, step) =
                timing.map_or_else(|| row(index), |clock| (Some(clock.tempo), Some(clock.step)));
            *beats = earlier(*beats, tempo.unwrap_or(master), step);
        }
        Self {
            beats: earlier(self.beats, master, Some(StepDuration::QUARTER)),
            tracks,
            ..self
        }
    }

    /// Whether the metronome counts and the tracks have not started.
    #[must_use]
    pub fn is_counting_in(&self) -> bool {
        self.beats < 0.0
    }

    fn step_at_track(&self, index: usize, row: &TrackRow) -> Option<(StepPosition, NonZeroUsize)> {
        let (step, length) = self.timing.get(index).copied().flatten().map_or_else(
            || (row.step.duration(), row.cell.len()),
            |clock| (clock.step, clock.cell_len),
        );
        Some((step.position_at(self.of_track(index))?, length))
    }

    /// Index in the audible cell. If an edit has removed that square,
    /// none of the remaining squares should light up in its place.
    ///
    /// This is for the playhead on screen, so floats are fine. Anything that is
    /// not a sensible position (NaN, negative, infinite) gives step 0.
    #[must_use]
    pub fn playhead_step(&self, index: usize, row: &TrackRow) -> usize {
        self.step_at_track(index, row).map_or(0, |(at, length)| {
            usize::try_from(at.index).unwrap_or_default() % length
        })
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
        let (at, _) = position.step_at_track(index, row)?;
        Some((at.next_boundary - beats) * seconds_per_beat(tempo))
    });
    playheads
        .chain(readout)
        .chain(position.grid_change.map(|delay| delay.as_secs_f64()))
        .filter(|left| left.is_finite() && *left > 0.0)
        .min_by(f64::total_cmp)
}
