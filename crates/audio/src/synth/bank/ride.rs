//! The built-in sounds of the ride cymbal.

use super::{Builtin, design};
use crate::synth::{Cymbal, Design};

/// What to start from when making an instrument like this one.
pub(super) const START: Design = Design::Cymbal(Cymbal::RIDE);

pub(super) static SOUNDS: &[Builtin] = &[
    // The tip of the stick on a heavy cymbal: a clear ping over a light wash.
    design(
        "Bright",
        Design::Cymbal(Cymbal {
            seconds: 2.2,
            brightness: 0.55,
            stick: 0.9,
            ping: 0.6,
            wash: 0.3,
            ..Cymbal::RIDE
        }),
    ),
    // A thin, hammered cymbal: lower and drier.
    design(
        "Dark",
        Design::Cymbal(Cymbal {
            seconds: 1.8,
            brightness: 0.35,
            stick: 0.8,
            ping: 0.5,
            wash: 0.25,
            ..Cymbal::RIDE
        }),
    ),
    // The shoulder of the stick on the edge: the whole cymbal roars.
    design(
        "Wash",
        Design::Cymbal(Cymbal {
            seconds: 2.8,
            brightness: 0.55,
            stick: 0.6,
            ping: 0.25,
            wash: 0.8,
            ..Cymbal::RIDE
        }),
    ),
];
