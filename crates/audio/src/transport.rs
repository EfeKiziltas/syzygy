//! What playback is doing.

/// What a [`Sequencer`](crate::Sequencer) is doing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Transport {
    /// No stroke is started. What was struck before may still ring.
    #[default]
    Stopped,
    /// The tracks play.
    Playing,
}
