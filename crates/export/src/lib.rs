//! File export for Syzygy.
//!
//! Turns a pattern into a Standard MIDI File or a WAV file. This crate opens
//! no files: it writes to whatever the caller gives it, a little at a time, so
//! a long export needs no memory for the whole file, or returns the bytes.
//!
//! - [`export_span`] says how much music an export should cover.
//! - [`write_midi`] writes the strokes as MIDI notes on the General MIDI
//!   drum channel, one MIDI track at a time; [`midi_bytes`] keeps them in memory.
//! - [`layout`] places the unrolled pattern (an [`Overview`](syzygy_engine::Overview)) on a page, and
//!   [`write_overview_svg`] writes that page as an SVG file.
//! - [`write_wav`] renders the pattern offline with the same code that plays
//!   it live, a few thousand frames at a time; [`wav_bytes`] keeps the file in memory.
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
//!         part: Instrument::Kick.into(),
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
mod overview;
mod span;
mod wav;

pub use error::ExportError;
pub use midi::{MAX_MIDI_STROKES, midi_bytes, midi_velocity, ticks_per_beat, write_midi};
pub use overview::{
    Colour, DEFAULT_PAGE_WIDTH, HEADER_HEIGHT, LayoutOptions, Line, MAX_PAGE_WIDTH, Piece,
    Playhead, Rect, Role, Shape, Sheet, SheetStyle, layout, look, write_overview_svg,
};
pub use span::{FALLBACK_BEATS, MAX_CYCLE_BEATS, export_span};
pub use wav::{
    MAX_TAIL_SECONDS, MAX_WAV_SECONDS, TAIL_SECONDS, ring_out, wav_bytes, write_wav,
    write_wav_with_progress,
};
