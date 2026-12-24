//! The built-in sounds of the hi-hat.
//!
//! Two thin cymbals that rattle against each other are close to noise: no tone
//! may stick out, or it sounds like a piece of metal pipe. So most of the sound
//! is noise in a few bands, over a dense and quiet shimmer.

use super::{Builtin, PLAIN, Recipe, Shimmer, burst, mode, recipe};
use crate::synth::{Cymbal, Design};

pub(super) static SOUNDS: &[Builtin] = &[
    // The foot holds the cymbals together: a short, dry tick.
    recipe(
        "Closed",
        Design::Cymbal(Cymbal {
            seconds: 0.16,
            brightness: 0.6,
            stick: 0.6,
            level: 0.85,
            ..Cymbal::HI_HAT
        }),
        Recipe {
            seconds: 0.16,
            level: 0.85,
            modes: &[mode(330.0, 1.0, 0.05), mode(520.0, 0.7, 0.04)],
            body: 0.05,
            shimmer: &[Shimmer {
                level: 0.3,
                count: 300,
                low_hz: 2_500.0,
                high_hz: 18_000.0,
                tilt: 0.6,
                low_seconds: 0.09,
                high_seconds: 0.11,
                rise_seconds: 0.0004,
            }],
            bursts: &[
                burst(0.6, (7_000.0, 16_000.0), 0.12, 0.2),
                burst(0.4, (2_500.0, 8_000.0), 0.09, 0.2),
                burst(0.14, (350.0, 1_500.0), 0.05, 0.0),
                burst(0.5, (4_000.0, 16_000.0), 0.012, 0.8),
            ],
            edge_hz: 24_000.0,
            drive: 1.2,
            ..PLAIN
        },
    ),
    // The foot has let go a little: the cymbals sizzle against each other.
    recipe(
        "Half-open",
        Design::Cymbal(Cymbal {
            seconds: 0.5,
            brightness: 0.6,
            stick: 0.4,
            level: 0.7,
            ..Cymbal::HI_HAT
        }),
        Recipe {
            seconds: 0.5,
            level: 0.7,
            modes: &[mode(330.0, 1.0, 0.1), mode(520.0, 0.7, 0.08)],
            body: 0.04,
            shimmer: &[Shimmer {
                level: 0.3,
                count: 400,
                low_hz: 1_500.0,
                high_hz: 18_000.0,
                tilt: 0.6,
                low_seconds: 0.35,
                high_seconds: 0.4,
                rise_seconds: 0.001,
            }],
            bursts: &[
                burst(0.65, (6_500.0, 15_000.0), 0.42, 0.1),
                burst(0.45, (2_500.0, 8_000.0), 0.34, 0.1),
                burst(0.12, (400.0, 1_800.0), 0.12, 0.0),
                burst(0.4, (4_000.0, 16_000.0), 0.015, 0.8),
            ],
            edge_hz: 24_000.0,
            drive: 1.3,
            ..PLAIN
        },
    ),
    // The cymbals ring freely.
    recipe(
        "Open",
        Design::Cymbal(Cymbal {
            seconds: 1.4,
            brightness: 0.55,
            stick: 0.4,
            level: 0.65,
            ..Cymbal::HI_HAT
        }),
        Recipe {
            seconds: 1.4,
            level: 0.65,
            modes: &[
                mode(330.0, 1.0, 0.5),
                mode(520.0, 0.7, 0.45),
                mode(790.0, 0.5, 0.4),
            ],
            body: 0.04,
            shimmer: &[Shimmer {
                level: 0.45,
                count: 500,
                low_hz: 700.0,
                high_hz: 18_000.0,
                tilt: 0.7,
                low_seconds: 1.3,
                high_seconds: 1.1,
                rise_seconds: 0.002,
            }],
            bursts: &[
                burst(0.6, (6_000.0, 15_000.0), 1.1, 0.1),
                burst(0.45, (2_300.0, 7_500.0), 1.0, 0.1),
                burst(0.12, (400.0, 1_800.0), 0.5, 0.0),
                burst(0.4, (4_000.0, 16_000.0), 0.015, 0.8),
            ],
            edge_hz: 24_000.0,
            drive: 1.3,
            ..PLAIN
        },
    ),
];
