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
#[cfg(test)]
mod timing;

pub use player::{AudioError, Notifier, Playback, Player, TrackPosition};

/// A stationary reading from a player after about a second of stereo playback
/// at 48 kHz, with one buffer of output delay. No device is opened.
///
/// # Errors
///
/// Returns the error if the player refuses the arrangement or Play.
#[cfg(feature = "test-support")]
pub fn primed_player(
    arrangement: syzygy_audio::Arrangement,
    tempo: syzygy_engine::Tempo,
) -> Result<Player, AudioError> {
    let (mut callback, mut player) = player::connect(48_000, 2, tempo, None)?;
    player.set_arrangement(arrangement)?;
    player.play()?;
    let delay = std::time::Duration::from_secs_f64(256.0 / 48_000.0);
    for _ in 0..188 {
        callback.process_with_latency(&mut [0.0; 512], Some(delay));
    }
    Ok(player)
}
