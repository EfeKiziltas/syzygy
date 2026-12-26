//! One rule for Play, Stop and automatic previews in both windows.
//! The queue may have accepted Play before the audio callback reports it.

use std::time::{Duration, Instant};
use syzygy_audio::Transport;
use syzygy_player::AudioError;

/// A Play or Stop that the audio thread did not take is sent again, but not
/// more often than this, so a thread that stays behind cannot keep the program busy.
pub const RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// What the transport can be told to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Start playing.
    Play,
    /// Stop playing.
    Stop,
}

/// What the window is waiting for from the transport.
#[derive(Debug, Clone, Copy)]
pub enum PendingCommand {
    /// There is nothing to send or to wait for.
    None,
    /// The queue did not take this command or the pattern was not ready.
    Retry {
        /// The last request that is still wanted.
        command: Command,
        /// The first instant when it may be sent again.
        next_try: Instant,
    },
    /// Play is in the queue, but the audio thread has yet to report it.
    PlaySent,
}

impl PendingCommand {
    /// An automatic stroke would otherwise fall inside the first beat.
    #[must_use]
    pub fn can_preview(&self, transport: Option<Transport>) -> bool {
        matches!(self, Self::None) && transport == Some(Transport::Stopped)
    }

    /// Keeps `command` to be sent at `next_try`, in place of one that was waiting.
    pub fn hold(&mut self, command: Command, next_try: Instant) {
        *self = PendingCommand::Retry { command, next_try };
    }

    /// Remember a refusal, or wait for the first buffer after Play.
    pub fn record(
        &mut self,
        command: Command,
        result: &Result<(), AudioError>,
        retry: bool,
        now: Instant,
    ) {
        match result {
            Err(AudioError::QueueFull) => {
                // Retry on the next frame, then at most once per interval.
                self.hold(command, if retry { now + RETRY_INTERVAL } else { now });
            }
            Ok(()) if command == Command::Play => *self = PendingCommand::PlaySent,
            _ => *self = PendingCommand::None,
        }
    }

    /// Whether `command` is waiting and is to be sent again now.
    ///
    /// Forget a command once the output reports its effect or is lost.
    /// An accepted Play is never sent again.
    pub fn due(&mut self, command: Command, now: Instant, transport: Option<Transport>) -> bool {
        let next_try = match *self {
            PendingCommand::Retry {
                command: wanted,
                next_try,
            } if wanted == command => Some(next_try),
            PendingCommand::PlaySent if command == Command::Play => None,
            _ => return false,
        };
        let heard =
            transport.is_none_or(|now| (now == Transport::Stopped) == (command == Command::Stop));
        if heard {
            *self = PendingCommand::None;
            return false;
        }
        next_try.is_some_and(|at| now >= at)
    }

    /// How long from `now` until the waiting command is sent again, if one waits.
    #[must_use]
    pub fn retry_wait(&self, now: Instant) -> Option<Duration> {
        match *self {
            PendingCommand::Retry { next_try, .. } => Some(next_try.saturating_duration_since(now)),
            PendingCommand::PlaySent | PendingCommand::None => None,
        }
    }
}
