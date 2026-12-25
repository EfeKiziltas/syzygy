//! Audio playback for Syzygy.
//!
//! Turns the strokes scheduled by `syzygy-engine` into sound. The audio
//! callback must stay real-time safe: no allocation, no locks and no I/O.
//!
//! The work is split so most of it can be tested without a sound card:
//!
//! - [`builtin_sound`] gives a built-in sound, which is a [`SoundSet`]: one
//!   [`Sound`] for each strength of stroke. [`builtin_names`] lists them.
//! - A [`Design`] makes a new instrument from a few knobs: a [`Drum`], a
//!   [`Bell`] or a [`Cymbal`]. A [`Start`] is one of them that is known well.
//! - [`decode_wav`] turns a WAV file into a user's own [`Sound`], which all
//!   strengths then share.
//! - An [`Arrangement`] is a pattern plus one [`SoundSet`] per track.
//! - [`Sequencer`] renders an arrangement into mono samples. It knows nothing
//!   about devices.
//! - [`Equalizer`] is a three-band tone control. Flat settings leave the sound
//!   bit-for-bit untouched.
//! - A [`ChannelStrip`] is an equalizer plus a volume control. Every track has
//!   one, set by [`StripSettings`] in its [`Arrangement`], and so does the
//!   master output. A neutral strip leaves the sound bit-for-bit untouched.
//! - [`limit`] closes the chain: it fits the final mix into full scale, for
//!   playback and for export alike, and leaves every quieter sample alone.
//! - A [`Mixer`] is the whole chain: sequencer, master strip, limiter. Playback
//!   and export both take their samples from one.
//! - [`Player`] connects a mixer to the default output device and lets the
//!   UI control it through a lock-free queue. The few lines that touch the
//!   device itself are in one small file, so everything else is tested
//!   without a sound card.

mod arrangement;
mod decode;
mod device;
mod eq;
mod limiter;
mod mixer;
mod player;
mod sequencer;
mod sound;
mod strip;
mod synth;

pub use arrangement::{Arrangement, ArrangementError, MIN_STEP, TrackId};
pub use decode::{MAX_SOUND_SECONDS, MAX_SOURCE_SAMPLE_RATE, SoundError, decode_wav};
pub use eq::{EqSettings, Equalizer, MAX_GAIN_DB};
pub use limiter::{LIMITER_THRESHOLD, limit};
pub use mixer::Mixer;
pub use player::{AudioError, Notifier, Player};
pub use sequencer::{MAX_TRACKS, Sequencer};
pub use sound::{Sound, SoundSet};
pub use strip::{ChannelStrip, StripSettings};
pub use synth::{
    Bell, Cymbal, Design, DesignError, Drum, Knob, Start, Unit, builtin_name, builtin_names,
    builtin_sound, design_like, gain, last_builtin,
};
