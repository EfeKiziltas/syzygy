//! File export for Syzygy.
//!
//! Turns a pattern into the bytes of a Standard MIDI File or a WAV file. This
//! crate does no file I/O: it returns the bytes and the caller writes them.
//!
//! - [`export_span`] says how much music an export should cover.
//! - [`midi_bytes`] writes the strokes as MIDI notes on the General MIDI
//!   drum channel.
//! - [`wav_bytes`] renders the pattern offline with the same code that plays
//!   it live.
//!
//! # Example
//!
//! ```
//! use syzygy_engine::{Beats, Instrument, Pattern, StepDuration, Tempo, Track};
//! use syzygy_export::midi_bytes;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let pattern = Pattern {
//!     tracks: vec![Track {
//!         instrument: Instrument::Kick,
//!         cell: "X...".parse()?,
//!         step: StepDuration::SIXTEENTH,
//!     }],
//! };
//! let bytes = midi_bytes(&pattern, Tempo::new(120)?, Beats::from_integer(4))?;
//! assert!(bytes.starts_with(b"MThd"));
//! # Ok(())
//! # }
//! ```

mod error;
mod midi;
mod span;
mod wav;

pub use error::ExportError;
pub use midi::{MAX_MIDI_STROKES, midi_bytes, midi_note, midi_velocity, ticks_per_beat};
pub use span::{FALLBACK_BEATS, MAX_CYCLE_BEATS, export_span};
pub use wav::{MAX_TAIL_SECONDS, MAX_WAV_SECONDS, TAIL_SECONDS, wav_bytes};
