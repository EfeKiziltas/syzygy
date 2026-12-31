//! The sound of Syzygy.
//!
//! Turns the strokes scheduled by `syzygy-engine` into samples. It knows nothing
//! of devices: `syzygy-player` plays the samples and `syzygy-export` writes them
//! to a file. What renders them, from the [`Mixer`] down, runs in the audio
//! callback and must stay real-time safe: no allocation, no locks and no I/O.
//!
//! - A [`Design`] makes the sound of an instrument from a few knobs: a [`Drum`], a
//!   [`Bell`] or a [`Cymbal`]. It is a [`SoundSet`]: one [`Sound`] for each strength
//!   of stroke. The kit supplies the knob settings.
//! - [`decode_wav`] turns a WAV file into a user's own [`Sound`], which all
//!   strengths then share.
//! - An [`Arrangement`] is a pattern plus one [`SoundSet`] per track.
//! - [`Sequencer`] renders an arrangement into mono samples. For practising it also
//!   plays a [`Metronome`], which an export never has.
//! - [`Equalizer`] is a three-band tone control. Flat settings leave the sound
//!   bit-for-bit untouched.
//! - A [`ChannelStrip`] is an equalizer plus a volume control. Every track has
//!   one, set by [`StripSettings`] in its [`Arrangement`], and so does the
//!   master output. A neutral strip leaves the sound bit-for-bit untouched.
//! - [`limit`] closes the chain: it fits the final mix into full scale, for
//!   playback and for export alike, and leaves every quieter sample alone.
//! - A [`Mixer`] is the whole chain: sequencer, master strip, limiter. Playback
//!   and export both take their samples from one.

mod arrangement;
mod decode;
mod eq;
mod limiter;
mod metronome;
mod mixer;
mod sequencer;
mod sound;
mod strip;
mod synth;
mod transport;

pub use arrangement::{Arrangement, ArrangementError, MIN_STEP, TrackId};
pub use decode::{MAX_SOUND_SECONDS, MAX_SOURCE_SAMPLE_RATE, SoundError, decode_wav};
pub use eq::{EqSettings, Equalizer, MAX_GAIN_DB};
pub use limiter::{LIMITER_THRESHOLD, limit};
pub use metronome::{ClickCache, ClickSound, CountIn, Metronome};
pub use mixer::Mixer;
pub use sequencer::{Audible, MAX_TRACKS, Sequencer, TrackClock};
pub use sound::{Sound, SoundSet};
pub use strip::{ChannelStrip, StripSettings};
pub use synth::{Bell, Cymbal, Design, DesignError, Drum, Flaw, Knob, Unit};
pub use transport::Transport;
