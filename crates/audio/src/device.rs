//! The calls into the sound card, and nothing else.
//!
//! This file only runs with a real output device, so it is kept free of
//! logic and left out of the coverage measurement (see `COVERAGE.md`). All
//! decisions, such as what a stream error means or how commands are handled,
//! live in `player.rs`, where they are tested without a device.

use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{OutputCallbackInfo, SampleFormat};
use drumapp_engine::Tempo;

use crate::player::{AudioError, Player, connect};

impl Player {
    /// Opens the default output device and starts a silent, stopped stream.
    ///
    /// # Errors
    ///
    /// Returns [`AudioError::NoOutputDevice`] when there is no output device,
    /// [`AudioError::UnsupportedFormat`] when it does not take `f32` samples,
    /// and [`AudioError::Backend`] when the audio system refuses to open or
    /// start the stream.
    pub fn new(tempo: Tempo) -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let supported = device.default_output_config()?;
        if supported.sample_format() != SampleFormat::F32 {
            return Err(AudioError::UnsupportedFormat(supported.sample_format()));
        }
        let config = supported.config();
        let (mut callback, player) =
            connect(config.sample_rate, usize::from(config.channels), tempo);
        let shared = Arc::clone(&callback.shared);

        let stream = device.build_output_stream(
            config,
            move |data: &mut [f32], _: &OutputCallbackInfo| callback.process(data),
            // Not the audio thread, so printing is fine here.
            move |error| {
                eprintln!("audio stream error: {error}");
                shared.record_error(&error);
            },
            None,
        )?;
        stream.play()?;
        Ok(player.keep_alive(stream))
    }
}
