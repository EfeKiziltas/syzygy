//! Playback on the sound card for Syzygy.
//!
//! A [`Player`] connects the [`Mixer`](syzygy_audio::Mixer) of `syzygy-audio` to
//! the default output device, and lets the UI control it through a lock-free
//! queue. The audio callback must stay real-time safe: no allocation, no locks
//! and no I/O.
//!
//! This is the only crate that knows the audio system of the computer, so what
//! makes sound without playing it, such as an export, does without one. The few
//! lines that touch the device itself are in one small file, so everything else
//! is tested without a sound card.

mod device;
mod player;
#[cfg(any(test, feature = "test-support"))]
pub mod timing;

pub use player::{AudioError, Notifier, Playback, Player, TrackPosition};
