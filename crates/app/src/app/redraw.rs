//! When the window has to be drawn again.

use std::time::{Duration, Instant};

use eframe::egui;

use super::DrumApp;
use crate::audio_link::RECONNECT_INTERVAL;
use syzygy_audio::Transport;
use syzygy_document::model::{Position, seconds_until_visible_change};

/// The window is never drawn more often than this while playing: 60 frames a second.
///
/// Without a cap the window would redraw as fast as the machine allows
/// whenever the display does not pace it (hidden, covered or on another screen).
pub(super) const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// The longest the window waits between draws while playing, in case the next change is unknown.
pub(super) const MAX_WAIT: Duration = Duration::from_millis(250);

/// How the window is being used right now, which says when it must be drawn again.
#[derive(Debug, Clone, Copy)]
pub(super) struct Activity<'a> {
    /// What the output had published when this frame began.
    pub(super) transport: Transport,
    /// Play was accepted but the first audio buffer has yet to arrive.
    pub(super) awaiting_play: bool,
    /// Play or Stop was pressed a moment ago and the audio thread has not answered yet.
    pub(super) settling: bool,
    /// There is no sound output and a new one is being looked for.
    pub(super) searching: bool,
    /// A Play or Stop is waiting to be sent again, and how long until then.
    pub(super) retrying: Option<Duration>,
    /// Where playback is, as heard, while there is an output.
    pub(super) position: Option<&'a Position>,
    /// How often the audio thread publishes its position.
    pub(super) buffer: Duration,
    /// How long until the window must be drawn once more, after a clock or the order
    /// of the tracks changed while playing; `None` if no such look is waiting.
    pub(super) look_again: Option<Duration>,
}

impl DrumApp {
    /// Asks egui to draw the window again when it can look different, if ever:
    /// for playback and the sound output, and when a notice goes away by itself.
    /// The transport, pending Play and position are as seen at the start of the frame.
    pub(super) fn schedule_repaint(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        transport: Transport,
        awaiting_play: bool,
        position: Option<&Position>,
    ) {
        self.playback.expire(now);
        let activity = Activity {
            transport,
            awaiting_play,
            settling: self.playback.is_settling(),
            searching: self.audio.searching(),
            retrying: self.audio.retry_wait(now),
            position,
            buffer: self.audio.buffer_duration(),
            look_again: self.playback.look_again(now),
        };
        let waits = [self.repaint_wait(activity), self.notices.next_end(now)];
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
    /// look. After a change of tempo, grid or order, the wait is cut short to
    /// the draw due after the next buffer (`look_again`), measured from
    /// when the audio accepted that change. So
    /// it is to the moment a Play or Stop that the audio thread did not take
    /// is sent again (`retrying`). While `settling` after Play or Stop it is
    /// every frame interval. If an accepted Play is still waiting for its
    /// first buffer after that, check again every [`MAX_WAIT`].
    /// While there is no sound output, try again after [`RECONNECT_INTERVAL`].
    /// Otherwise a stopped window waits for input or a file action.
    pub(super) fn repaint_wait(&self, activity: Activity<'_>) -> Option<Duration> {
        if activity.transport != Transport::Stopped {
            // A cached clock may predate an accepted edit, including the
            // deadline for its first audible frame. Read again promptly.
            if activity.position.is_some_and(|position| position.cached) {
                return Some(FRAME_INTERVAL);
            }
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
        } else if activity.awaiting_play {
            Some(MAX_WAIT)
        } else if activity.searching {
            Some(RECONNECT_INTERVAL)
        } else {
            None
        }
    }
}
