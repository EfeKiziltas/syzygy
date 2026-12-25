//! When the window has to be drawn again.

use std::time::{Duration, Instant};

use eframe::egui;

use super::DrumApp;
use crate::audio_link::RECONNECT_INTERVAL;
use syzygy::model::{Position, seconds_until_visible_change};

/// The window is never drawn more often than this while playing: 60 frames a second.
///
/// Without a cap the window would redraw as fast as the machine allows
/// whenever the display does not pace it (hidden, covered or on another screen).
pub(super) const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// The longest the window waits between draws while playing, in case the next change is unknown.
pub(super) const MAX_WAIT: Duration = Duration::from_millis(250);

/// How the window is being used right now, which says when it must be drawn again.
#[derive(Debug, Clone, Copy)]
pub(super) struct Activity {
    /// The sound output is playing.
    pub(super) playing: bool,
    /// Play or Stop was pressed a moment ago and the audio thread has not answered yet.
    pub(super) settling: bool,
    /// There is no sound output and a new one is being looked for.
    pub(super) searching: bool,
    /// A Play or Stop is waiting to be sent again, and how long until then.
    pub(super) retrying: Option<Duration>,
    /// Where playback is, as heard, while there is an output.
    pub(super) position: Option<Position>,
    /// How often the audio thread publishes its position.
    pub(super) buffer: Duration,
    /// How long until the window must be drawn once more, after the order of
    /// the tracks changed while playing; `None` if no such look is waiting.
    pub(super) look_again: Option<Duration>,
}

impl DrumApp {
    /// Asks egui to draw the window again when it can look different, if ever:
    /// for playback and the sound output, when a notice goes away by itself, and
    /// when the recovery copy is to be written.
    /// `playing` and `position` are what this frame was drawn from.
    pub(super) fn schedule_repaint(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        playing: bool,
        position: Option<Position>,
    ) {
        // What is over is forgotten.
        self.settle_until = self.settle_until.filter(|until| now < *until);
        self.look_again = self.look_again.filter(|at| now < *at);
        let activity = Activity {
            playing,
            settling: self.settle_until.is_some(),
            searching: self.audio.searching(),
            retrying: self.audio.retry_wait(now),
            position,
            buffer: self.audio.buffer_duration(),
            look_again: self.look_again.map(|at| at.saturating_duration_since(now)),
        };
        let waits = [
            self.repaint_wait(activity),
            self.notices.next_end(now),
            self.copy.wait(now),
        ];
        for wait in waits.into_iter().flatten() {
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
    pub(super) fn repaint_wait(&self, activity: Activity) -> Option<Duration> {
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
}
