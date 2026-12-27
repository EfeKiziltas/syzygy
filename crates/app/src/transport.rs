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
    /// What a press means now. A second press cancels even a Play the
    /// device has not yet accepted or reported.
    #[must_use]
    pub fn button(&self, reported: Transport) -> Command {
        if self.can_preview(Some(reported)) {
            Command::Play
        } else {
            Command::Stop
        }
    }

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

    /// What is waiting for a retry or the first buffer, if anything.
    #[must_use]
    pub const fn command(&self) -> Option<Command> {
        match *self {
            Self::None => None,
            Self::Retry { command, .. } => Some(command),
            Self::PlaySent => Some(Command::Play),
        }
    }

    /// Which command should be sent again now, if any.
    ///
    /// An accepted Play is never sent again. A refused Stop must reach
    /// the device even if it still reports Stopped from before a queued Play.
    pub fn due(&mut self, now: Instant, transport: Option<Transport>) -> Option<Command> {
        let command = self.command()?;
        if transport.is_none_or(|state| command == Command::Play && state != Transport::Stopped) {
            *self = PendingCommand::None;
            return None;
        }
        (self.retry_wait(now)? == Duration::ZERO).then_some(command)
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
