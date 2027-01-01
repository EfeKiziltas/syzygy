//! The calls into the sound card, and nothing else.
//!
//! This file only runs with a real output device, so it is kept free of
//! logic and left out of the coverage measurement (see `COVERAGE.md`). All
//! decisions, such as what a stream error means or how commands are handled,
//! live in `player.rs`, where they are tested without a device.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Device, OutputCallbackInfo, SampleFormat, StreamConfig};
use syzygy_engine::Tempo;

use crate::player::{AudioError, Notifier, Player, connect, requested_buffer_size};

impl Player {
    /// Opens the default output device and starts a silent, stopped stream.
    ///
    /// A small fixed device buffer is requested to keep the delay down; if the
    /// device refuses it, the device's default buffer size is used instead.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::NoOutputDevice`] when there is no output device,
    /// [`AudioError::UnsupportedFormat`] when it does not take `f32` samples,
    /// and [`AudioError::Backend`] when the audio system refuses to open or
    /// start the stream.
    pub fn new(tempo: Tempo) -> Result<Self, AudioError> {
        Self::open_default(tempo, None)
    }

    /// Like [`Player::new`], and calls `notifier` when the audio system
    /// reports that the output can no longer be used, so the caller can wake
    /// up and look at [`Player::has_failed`].
    ///
    /// A separate thread calls the notifier at most once per stream.
    /// A buffer underrun alone never calls the notifier.
    ///
    /// # Errors
    ///
    /// The same as [`Player::new`], or [`AudioError::Notifier`] if the
    /// notification thread could not start.
    pub fn with_notifier(tempo: Tempo, notifier: Notifier) -> Result<Self, AudioError> {
        Self::open_default(tempo, Some(notifier))
    }

    fn open_default(tempo: Tempo, notifier: Option<Notifier>) -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let supported = device.default_output_config()?;
        if supported.sample_format() != SampleFormat::F32 {
            return Err(AudioError::UnsupportedFormat(supported.sample_format()));
        }
        let default = supported.config();
        let small = StreamConfig {
            buffer_size: requested_buffer_size(supported.buffer_size()),
            ..default
        };
        // The callback is moved into the stream, so a second try needs a new one.
        let player = open(&device, small, tempo, notifier.clone()).or_else(|_| {
            let default = StreamConfig {
                buffer_size: BufferSize::Default,
                ..default
            };
            open(&device, default, tempo, notifier)
        })?;
        Ok(player)
    }
}

/// Builds and starts a stream with `config`.
fn open(
    device: &Device,
    config: StreamConfig,
    tempo: Tempo,
    notifier: Option<Notifier>,
) -> Result<Player, AudioError> {
    let channels = usize::from(config.channels);
    let (mut callback, player) = connect(config.sample_rate, channels, tempo, notifier)?;
    let shared = Arc::clone(&callback.shared);
    let stream = device.build_output_stream(
        config,
        move |data: &mut [f32], info: &OutputCallbackInfo| {
            let time = info.timestamp();
            let latency = time.playback.checked_duration_since(time.callback);
            callback.process_with_latency(data, latency);
        },
        // An overload on a Mac or a lost device on Linux can reach this
        // callback on the real-time thread. See `record_error`.
        move |error| shared.record_error(&error),
        None,
    )?;
    stream.play()?;
    Ok(player.keep_alive(stream))
}
