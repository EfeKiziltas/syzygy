//! Audio playback for drumapp.
//!
//! Turns the strokes scheduled by `drumapp-engine` into sound. The audio
//! callback must stay real-time safe: no allocation, no locks and no I/O.
//!
//! The work is split in two so most of it can be tested without a sound card:
//!
//! - [`Sequencer`] renders a pattern into mono samples. It knows nothing about
//!   devices.
//! - [`Player`] connects a sequencer to the default output device and lets the
//!   UI control it through a lock-free queue.

mod kit;
mod player;
mod sequencer;

pub use kit::{Kit, gain};
pub use player::{AudioError, Player};
pub use sequencer::{MAX_TRACKS, Sequencer};
