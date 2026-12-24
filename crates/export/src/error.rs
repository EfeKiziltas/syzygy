use std::io;

use thiserror::Error;

/// Reasons an export can fail.
#[derive(Debug, Error)]
pub enum ExportError {
    /// The pattern has no tracks, so there is nothing to export.
    #[error("the pattern has no tracks")]
    EmptyPattern,
    /// The requested span is too long for the file format or for a sensible file
    /// size, or it holds more strokes than a MIDI export allows.
    #[error("the pattern is too long or too dense to export")]
    TooLong,
    /// The sample rate must be greater than zero.
    #[error("the sample rate must be greater than zero")]
    InvalidSampleRate,
    /// The MIDI writer failed.
    #[error("could not write the MIDI file: {0}")]
    Midi(#[source] io::Error),
    /// The SVG could not be written.
    #[error("could not write the SVG file: {0}")]
    Svg(#[source] io::Error),
    /// The WAV writer failed.
    #[error("could not write the WAV file: {0}")]
    Wav(#[from] hound::Error),
}
