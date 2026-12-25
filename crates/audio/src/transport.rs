//! What playback is doing.

/// What a [`Sequencer`](crate::Sequencer) is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Transport {
    /// No time passes. What was struck before may still ring, and a single stroke or
    /// click can be heard.
    #[default]
    Stopped,
    /// The metronome counts, and the tracks start when it is done.
    CountingIn,
    /// The tracks play.
    Playing,
}
